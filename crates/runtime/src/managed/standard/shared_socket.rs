//! Lifetime and directional ownership shared by full-duplex socket resources.
//! A lease keeps its OS handle alive during a wait; close unpublishes it first.
use super::socket_readiness::{self, Direction, Wait};
use super::*;
use std::{
    net::{Shutdown, TcpStream, UdpSocket},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

pub(in crate::managed) trait Duplex: Send + Sync + 'static {
    const BUSY: i32;
    fn nonblocking(&self) -> io::Result<()>;
    fn interrupt(&self);
}

impl Duplex for TcpStream {
    const BUSY: i32 = xb_abi::TCP_DIRECTION_BUSY_ERROR;
    fn nonblocking(&self) -> io::Result<()> {
        self.set_nonblocking(true)
    }
    fn interrupt(&self) {
        let _ = self.shutdown(Shutdown::Both);
    }
}

impl Duplex for UdpSocket {
    const BUSY: i32 = xb_abi::UDP_DIRECTION_BUSY_ERROR;
    fn nonblocking(&self) -> io::Result<()> {
        self.set_nonblocking(true)
    }
    fn interrupt(&self) {
        // An unconnected datagram socket cannot rely on TCP shutdown.
        // The bounded readiness wait observes the unpublished socket.
    }
}

pub(in crate::managed) struct Socket<S: Duplex>(pub(super) Arc<Connection<S>>);

impl<S: Duplex> Clone for Socket<S> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<S: Duplex> super::super::threads::ResourceType for Socket<S> {}

pub(super) struct Connection<S>(pub(super) Mutex<State<S>>);
pub(super) struct State<S> {
    pub(super) socket: Option<Arc<S>>,
    pub(super) reading: bool,
    pub(super) writing: bool,
    #[cfg(test)]
    pub(super) read_waits: usize,
    #[cfg(test)]
    pub(super) write_gate: Option<WriteWaitGate>,
}

#[cfg(test)]
pub(super) struct WriteWaitGate {
    pub(super) reached: std::sync::mpsc::Sender<()>,
    pub(super) resume: std::sync::mpsc::Receiver<()>,
}

impl<S> State<S> {
    fn busy(&mut self, direction: Direction) -> &mut bool {
        match direction {
            Direction::Read => &mut self.reading,
            Direction::Write => &mut self.writing,
        }
    }
}

// The direction is reserved even while resolving a host, but reserving a
// direction alone must not retain the OS descriptor after close.
pub(super) struct Permit<'a, S: Duplex> {
    pub(super) connection: &'a Connection<S>,
    pub(super) direction: Direction,
}

pub(super) struct Lease<'a, S: Duplex> {
    pub(super) permit: Permit<'a, S>,
    pub(super) socket: Arc<S>,
}

impl<S: Duplex> Drop for Permit<'_, S> {
    fn drop(&mut self) {
        *self.connection.0.lock().unwrap().busy(self.direction) = false;
    }
}

impl<S: Duplex> Connection<S> {
    fn acquire<R>(
        &self,
        direction: Direction,
        retain: impl FnOnce(&Arc<S>) -> R,
    ) -> Result<(Permit<'_, S>, R), i32> {
        let mut state = self.0.lock().unwrap();
        let socket = retain(state.socket.as_ref().ok_or(NETWORK_ERROR)?);
        let busy = state.busy(direction);
        if *busy {
            return Err(S::BUSY);
        }
        *busy = true;
        Ok((
            Permit {
                connection: self,
                direction,
            },
            socket,
        ))
    }

    pub(super) fn lease(&self, direction: Direction) -> Result<Lease<'_, S>, i32> {
        self.acquire(direction, Arc::clone)
            .map(|(permit, socket)| Lease { permit, socket })
    }

    pub(super) fn reserve(&self, direction: Direction) -> Result<Permit<'_, S>, i32> {
        self.acquire(direction, |_| ()).map(|(permit, ())| permit)
    }

    // Only short, nonblocking OS operations belong here. Completion and
    // removing the published socket are ordered by the same mutex.
    pub(super) fn with_open<T>(&self, op: impl FnOnce(&S) -> T) -> Result<T, i32> {
        let state = self.0.lock().unwrap();
        Ok(op(state.socket.as_deref().ok_or(NETWORK_ERROR)?))
    }

    pub(super) fn closed(&self) -> bool {
        self.0.lock().unwrap().socket.is_none()
    }

    pub(super) fn close(&self) -> bool {
        let (socket, waiting) = {
            let mut state = self.0.lock().unwrap();
            (state.socket.take(), state.reading || state.writing)
        };
        if let Some(socket) = socket {
            if waiting {
                socket.interrupt();
            }
            true
        } else {
            false
        }
    }
}

// Type erasure here is confined to worker-failure cleanup. No strong reference
// keeps a socket alive after the argument and its aliases have been released.
pub(super) trait Cancel: Send + Sync {
    fn cancel(&self);
}
impl<S: Duplex> Cancel for Connection<S> {
    fn cancel(&self) {
        self.close();
    }
}
pub(in crate::managed) struct WeakSocket(pub(super) Weak<dyn Cancel>);
impl WeakSocket {
    pub(in crate::managed) fn close(&self) {
        if let Some(socket) = self.0.upgrade() {
            socket.cancel();
        }
    }
}

impl<S: Duplex> Socket<S> {
    pub(in crate::managed) fn new(socket: S) -> Result<Self, i32> {
        socket.nonblocking().map_err(|_| NETWORK_ERROR)?;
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
    pub(super) fn object(socket: S) -> Result<Word, i32> {
        Ok(object(Object::thread_resource(Self::new(socket)?)))
    }
    pub(in crate::managed) fn closed(&self) -> bool {
        self.0.closed()
    }
    pub(super) fn close(&self) {
        self.0.close();
    }
    pub(in crate::managed) fn downgrade(&self) -> WeakSocket {
        WeakSocket(Arc::downgrade(&self.0) as Weak<dyn Cancel>)
    }
}

impl<S: Duplex + socket_readiness::Descriptor> Permit<'_, S> {
    pub(super) fn poll_published(&self) -> Result<Wait, i32> {
        let socket = self
            .connection
            .0
            .lock()
            .unwrap()
            .socket
            .clone()
            .ok_or(NETWORK_ERROR)?;
        self.poll(&socket)
    }

    pub(super) fn poll(&self, socket: &S) -> Result<Wait, i32> {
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
        if self.connection.closed() {
            return Err(NETWORK_ERROR);
        }
        #[cfg(test)]
        if let Some(gate) = &gate {
            gate.reached.send(()).unwrap();
        }

        // No lock held during OS poll; this is a cancellation checkpoint,
        // not a public timeout. TCP shutdown may not wake all providers.
        let result = socket_readiness::wait(socket, self.direction, Duration::from_millis(100));
        #[cfg(test)]
        if let Some(gate) = gate {
            gate.resume.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        if self.connection.closed() {
            Err(NETWORK_ERROR)
        } else {
            result
        }
    }
}
