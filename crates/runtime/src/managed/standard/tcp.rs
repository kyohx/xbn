//! TCP connections, shared across threads at worker start. A lease protects each I/O direction,
//! but the state lock is never held while waiting for socket readiness.
use super::socket_readiness::{self, Direction, Wait};
use super::*;
use std::{
    io::Read,
    net::{Shutdown, TcpStream},
    sync::{Arc, Mutex, Weak},
};
use xb_abi::TCP_DIRECTION_BUSY_ERROR;

#[derive(Clone)]
pub(in crate::managed) struct TcpConnection(Arc<Connection>);
impl super::super::threads::ResourceType for TcpConnection {}

pub(in crate::managed) struct WeakTcpConnection(Weak<Connection>);

struct Connection(Mutex<State>);
struct State {
    socket: Option<Arc<TcpStream>>,
    reading: bool,
    writing: bool,
    #[cfg(test)]
    read_waits: usize,
    #[cfg(test)]
    write_gate: Option<WriteWaitGate>,
}

#[cfg(test)]
struct WriteWaitGate {
    reached: std::sync::mpsc::Sender<()>,
    resume: std::sync::mpsc::Receiver<()>,
}

impl State {
    fn busy(&mut self, direction: Direction) -> &mut bool {
        match direction {
            Direction::Read => &mut self.reading,
            Direction::Write => &mut self.writing,
        }
    }
}

struct Lease<'a> {
    connection: &'a Connection,
    socket: Arc<TcpStream>,
    direction: Direction,
}

// Winsock shutdown does not guarantee completion of already-issued blocking
// receives. A bounded readiness wait (not an I/O timeout) lets both directions
// observe close even if the provider never signals readiness after shutdown.
const CLOSE_CHECK_MS: i32 = 100;

#[derive(Clone, Copy)]
enum Readiness {
    Retry,
    Hangup,
}

fn wait_ready(socket: &TcpStream, direction: Direction) -> Result<Readiness, i32> {
    let timeout = std::time::Duration::from_millis(CLOSE_CHECK_MS as u64);
    match socket_readiness::wait(socket, direction, timeout)? {
        Wait::Events(events) if events.error() => Err(NETWORK_ERROR),
        Wait::Events(events) if events.hangup() => Ok(Readiness::Hangup),
        _ => Ok(Readiness::Retry),
    }
}

impl Lease<'_> {
    fn wait_ready(&self) -> Result<Readiness, i32> {
        #[cfg(test)]
        let gate = {
            let mut state = self.connection.0.lock().unwrap();
            match self.direction {
                Direction::Read => {
                    state.read_waits += 1;
                    None
                }
                Direction::Write => state.write_gate.take(),
            }
        };
        let readiness = if self.connection.closed() {
            Err(NETWORK_ERROR)
        } else {
            // The test observes a genuine WouldBlock before the OS poll.
            // Hold the *retry* after poll, never the state lock or socket
            // poll itself. This prevents successful buffering racing the
            // test's explicit close / peer-drain action.
            #[cfg(test)]
            if let Some(gate) = &gate {
                gate.reached.send(()).unwrap();
            }
            let readiness = wait_ready(&self.socket, self.direction);
            #[cfg(test)]
            if let Some(gate) = gate {
                gate.resume
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
            }
            readiness
        };
        match readiness {
            Ok(readiness) if !self.connection.closed() => Ok(readiness),
            _ => {
                self.connection.close();
                Err(NETWORK_ERROR)
            }
        }
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        *self.connection.0.lock().unwrap().busy(self.direction) = false;
    }
}

impl Connection {
    fn lease(&self, direction: Direction) -> Result<Lease<'_>, i32> {
        let mut state = self.0.lock().unwrap();
        let socket = state.socket.as_ref().ok_or(NETWORK_ERROR)?.clone();
        let busy = state.busy(direction);
        if *busy {
            return Err(TCP_DIRECTION_BUSY_ERROR);
        }
        *busy = true;
        Ok(Lease {
            connection: self,
            socket,
            direction,
        })
    }

    fn closed(&self) -> bool {
        self.0.lock().unwrap().socket.is_none()
    }

    // Linearization point for close is removing the published socket. Existing
    // leases keep the OS descriptor alive until readiness waits leave.
    fn close(&self) -> bool {
        let (socket, waiting) = {
            let mut state = self.0.lock().unwrap();
            (state.socket.take(), state.reading || state.writing)
        };
        if let Some(socket) = socket {
            // With no lease, dropping the socket closes it immediately.
            // Active leases retain a descriptor and need explicit shutdown.
            if waiting {
                let _ = socket.shutdown(Shutdown::Both);
            }
            true
        } else {
            false
        }
    }
}

impl TcpConnection {
    pub(in crate::managed) fn new(socket: TcpStream) -> Result<Self, i32> {
        socket.set_nonblocking(true).map_err(|_| NETWORK_ERROR)?;
        Ok(Self(Arc::new(Connection(Mutex::new(State {
            socket: Some(Arc::new(socket)),
            reading: false,
            writing: false,
            #[cfg(test)]
            read_waits: 0,
            #[cfg(test)]
            write_gate: None,
        })))))
    }

    pub(super) fn object(socket: TcpStream) -> Result<Word, i32> {
        Ok(object(Object::thread_resource(Self::new(socket)?)))
    }

    pub(in crate::managed) fn closed(&self) -> bool {
        self.0.closed()
    }

    pub(super) fn close(&self) {
        self.0.close();
    }

    pub(in crate::managed) fn downgrade(&self) -> WeakTcpConnection {
        WeakTcpConnection(Arc::downgrade(&self.0))
    }

    pub(super) fn read(&self, count: Word) -> Result<Word, i32> {
        let count = u64::try_from(count).map_err(|_| VALUE_ERROR)?;
        let lease = self.0.lease(Direction::Read)?;
        let mut data = vec![0; count.min(64 * 1024) as usize];
        if data.is_empty() {
            return Ok(bytes(data)); // A zero-size request is not EOF.
        }
        let mut socket = &*lease.socket;
        let mut hung_up = false;
        let size = loop {
            match socket.read(&mut data) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    // A hang-up still permits buffered reads and EOF. If the
                    // provider reports WouldBlock instead, treat it as a
                    // transport error rather than spinning on persistent HUP.
                    if hung_up {
                        self.0.close();
                        return Err(NETWORK_ERROR);
                    }
                    hung_up = matches!(lease.wait_ready()?, Readiness::Hangup);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    if self.0.closed() {
                        return Err(NETWORK_ERROR);
                    }
                }
                Ok(size) => break size,
                Err(_) => {
                    self.0.close();
                    return Err(NETWORK_ERROR);
                }
            }
        };
        if size == 0 {
            // Remote EOF terminates the whole shared connection. If a local
            // close won the race, report the interrupted read as an error.
            if !self.0.close() {
                return Err(NETWORK_ERROR);
            }
        } else if self.0.closed() {
            return Err(NETWORK_ERROR);
        }
        net::finish_tcp_read(&mut data, size);
        Ok(bytes(data))
    }

    fn write(&self, data: &[u8]) -> Result<Word, i32> {
        let lease = self.0.lease(Direction::Write)?;
        let mut socket = &*lease.socket;
        write_ready(
            data,
            |remaining| socket.write(remaining),
            || lease.wait_ready(),
            || self.0.closed(),
            || {
                self.0.close();
            },
        )
    }
}

// Advance only by bytes the provider reports as sent. Keep this loop shared
// between the real socket and deterministic partial-write regression tests.
#[inline(always)]
fn write_ready(
    data: &[u8],
    mut write: impl FnMut(&[u8]) -> io::Result<usize>,
    mut wait_ready: impl FnMut() -> Result<Readiness, i32>,
    closed: impl Fn() -> bool,
    close: impl Fn(),
) -> Result<Word, i32> {
    let mut remaining = data;
    while !remaining.is_empty() {
        match write(remaining) {
            Ok(0) => {
                close();
                return Err(NETWORK_ERROR);
            }
            Ok(size) => remaining = &remaining[size..],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if matches!(wait_ready()?, Readiness::Hangup) {
                    close();
                    return Err(NETWORK_ERROR);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => {
                close();
                return Err(NETWORK_ERROR);
            }
        }
        if !remaining.is_empty() && closed() {
            return Err(NETWORK_ERROR);
        }
    }
    if closed() {
        return Err(NETWORK_ERROR);
    }
    Ok(0)
}

impl WeakTcpConnection {
    pub(in crate::managed) fn close(&self) {
        if let Some(connection) = self.0.upgrade() {
            connection.close();
        }
    }
}

// Keep older object files linkable. Legacy operation IDs share the unified
// resource, including TcpShare (now merely adds an owner of the connection).
pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    use Operation::*;
    let target = args.get(0);
    let socket = target.thread_ref::<TcpConnection>().ok_or(VALUE_ERROR)?;
    match op {
        TcpShare => {
            if socket.closed() {
                return Err(NETWORK_ERROR);
            }
            Ok(object(Object::thread_resource(socket.clone())))
        }
        TcpRead | TcpSharedRead => socket.read(args.word(1)),
        TcpWrite | TcpSharedWrite => socket.write(&args.bytes(1)),
        TcpClose | TcpSharedClose => {
            socket.close();
            Ok(0)
        }
        IsClosed | TcpSharedIsClosed => Ok(Word::from(socket.closed())),
        _ => Err(VALUE_ERROR),
    }
}

#[cfg(test)]
mod tests;
