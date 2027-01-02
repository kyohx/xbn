//! Explicitly shared TCP connections. A lease protects each I/O direction,
//! but the state lock is never held while the operating system may block.
use super::*;
use std::{
    io::Read,
    net::{Shutdown, TcpStream},
    sync::{Arc, Mutex, Weak},
};
use xb_abi::TCP_DIRECTION_BUSY_ERROR;

#[derive(Clone)]
pub(in crate::managed) struct SharedTcp(Arc<Connection>);
impl super::super::threads::ResourceType for SharedTcp {}

pub(in crate::managed) struct WeakSharedTcp(Weak<Connection>);

struct Connection(Mutex<State>);
struct State {
    socket: Option<Arc<TcpStream>>,
    reading: bool,
    writing: bool,
}

#[derive(Clone, Copy)]
enum Direction {
    Read,
    Write,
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
    // leases hold the OS descriptor alive until shutdown returns their I/O.
    fn close(&self) -> bool {
        let socket = self.0.lock().unwrap().socket.take();
        if let Some(socket) = socket {
            // Repeated close is harmless; even a disconnected peer cannot keep
            // this socket in the shared object. shutdown wakes pending I/O.
            let _ = socket.shutdown(Shutdown::Both);
            true
        } else {
            false
        }
    }
}

impl SharedTcp {
    pub(in crate::managed) fn new(socket: TcpStream) -> Self {
        Self(Arc::new(Connection(Mutex::new(State {
            socket: Some(Arc::new(socket)),
            reading: false,
            writing: false,
        }))))
    }

    pub(in crate::managed) fn closed(&self) -> bool {
        self.0.closed()
    }

    pub(in crate::managed) fn downgrade(&self) -> WeakSharedTcp {
        WeakSharedTcp(Arc::downgrade(&self.0))
    }

    fn read(&self, count: Word) -> Result<Word, i32> {
        let count = u64::try_from(count).map_err(|_| VALUE_ERROR)?;
        let lease = self.0.lease(Direction::Read)?;
        let mut data = vec![0; count.min(64 * 1024) as usize];
        if data.is_empty() {
            return Ok(bytes(data)); // A zero-size request is not EOF.
        }
        let mut socket = &*lease.socket;
        let size = loop {
            match socket.read(&mut data) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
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
        if socket.write_all(data).is_err() {
            self.0.close();
            return Err(NETWORK_ERROR);
        }
        if self.0.closed() {
            return Err(NETWORK_ERROR);
        }
        Ok(0)
    }
}

impl WeakSharedTcp {
    pub(in crate::managed) fn close(&self) {
        if let Some(connection) = self.0.upgrade() {
            connection.close();
        }
    }
}

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    use Operation::*;
    if op == TcpShare {
        let mut source = args.get_mut(0);
        let Object::TcpStream(stream) = &mut *source else {
            return Err(VALUE_ERROR);
        };
        let socket = stream.take().ok_or(NETWORK_ERROR)?;
        return Ok(object(Object::thread_resource(SharedTcp::new(socket))));
    }
    let target = args.get(0);
    let socket = target.thread_ref::<SharedTcp>().ok_or(VALUE_ERROR)?;
    match op {
        TcpSharedRead => socket.read(args.word(1)),
        TcpSharedWrite => socket.write(&args.bytes(1)),
        TcpSharedClose => {
            socket.0.close();
            Ok(0)
        }
        TcpSharedIsClosed => Ok(Word::from(socket.closed())),
        _ => Err(VALUE_ERROR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::TcpListener,
        time::{Duration, Instant},
    };

    fn pair() -> (SharedTcp, TcpStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (socket, _) = listener.accept().unwrap();
        for s in [&socket, &peer] {
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            s.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        }
        (SharedTcp::new(socket), peer)
    }

    fn read_bytes(socket: &SharedTcp, count: Word) -> Result<Vec<u8>, i32> {
        let word = socket.read(count)?;
        let handle = unsafe { Handle::from_owned_word(word) }.unwrap();
        let result = match &*handle.borrow() {
            Object::Bytes(bytes) => bytes.clone(),
            _ => panic!("expected bytes"),
        };
        Ok(result)
    }

    fn wait_reading(socket: &SharedTcp) {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if socket.0.0.lock().unwrap().reading {
                return;
            }
            assert!(Instant::now() < until, "no read reservation");
            std::thread::yield_now();
        }
    }

    #[test]
    fn shared_tcp_duplex_leases_and_close() {
        let (socket, mut peer) = pair();
        let read = socket.0.lease(Direction::Read).unwrap();
        let write = socket.0.lease(Direction::Write).unwrap();
        assert!(matches!(socket.read(1), Err(TCP_DIRECTION_BUSY_ERROR)));
        assert_eq!(socket.write(b"x"), Err(TCP_DIRECTION_BUSY_ERROR));
        assert!(!socket.0.closed());
        drop(read);
        assert_eq!(read_bytes(&socket, 0), Ok(vec![]));
        assert!(!socket.0.closed());
        drop(write);

        let receiver = socket.clone();
        let thread = std::thread::spawn(move || read_bytes(&receiver, 1));
        wait_reading(&socket);
        // A real reading lease is active, not just a worker-start notification.
        assert!(matches!(socket.read(1), Err(TCP_DIRECTION_BUSY_ERROR)));
        assert_eq!(socket.write(b"A"), Ok(0));
        let mut data = [0];
        peer.read_exact(&mut data).unwrap();
        assert_eq!(data, *b"A");
        peer.write_all(b"B").unwrap();
        assert_eq!(thread.join().unwrap(), Ok(b"B".to_vec()));
        assert!(!socket.0.closed());

        let receiver = socket.clone();
        let thread = std::thread::spawn(move || read_bytes(&receiver, 1));
        wait_reading(&socket);
        assert!(socket.0.close());
        assert!(!socket.0.close());
        assert!(socket.0.closed());
        assert_eq!(thread.join().unwrap(), Err(NETWORK_ERROR));
        assert_eq!(socket.write(b"x"), Err(NETWORK_ERROR));
        assert_eq!(read_bytes(&socket, 0), Err(NETWORK_ERROR));
    }

    // Limit real socket buffers, then observe backpressure rather than assuming
    // that one huge send will block on every OS. Only tests set buffer sizes.
    #[cfg(unix)]
    fn limit_buffers(sender: &TcpStream, peer: &TcpStream) {
        use rustix::net::sockopt::*;
        set_socket_send_buffer_size(sender, 4096).unwrap();
        set_socket_recv_buffer_size(peer, 4096).unwrap();
    }

    #[cfg(windows)]
    fn limit_buffers(sender: &TcpStream, peer: &TcpStream) {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::*;
        for (socket, option) in [(sender, SO_SNDBUF), (peer, SO_RCVBUF)] {
            let size = 4096_i32;
            // SAFETY: The socket remains live and size is a valid int option.
            let status = unsafe {
                setsockopt(
                    socket.as_raw_socket() as SOCKET,
                    SOL_SOCKET,
                    option,
                    (&size as *const i32).cast(),
                    std::mem::size_of_val(&size) as i32,
                )
            };
            if status == SOCKET_ERROR {
                panic!("setsockopt({option}) failed: {}", unsafe {
                    WSAGetLastError()
                });
            }
        }
    }

    #[test]
    fn shared_tcp_close_wakes_a_blocked_write_and_releases_lease() {
        let (socket, peer) = pair();
        let sender = socket.0.0.lock().unwrap().socket.as_ref().unwrap().clone();
        limit_buffers(&sender, &peer);
        // A nonblocking prefill provides an OS-level witness of backpressure;
        // the peer never reads. Small sends also avoid provider limits on
        // very large individual send requests.
        sender.set_nonblocking(true).unwrap();
        let mut raw = &*sender;
        let mut filled = 0;
        let start = Instant::now();
        let mut last_progress = start;
        loop {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "prefill never stabilized"
            );
            match raw.write(&[b'x'; 4096]) {
                Ok(n) => {
                    assert!(n > 0, "prefill made no progress");
                    filled += n;
                    last_progress = Instant::now();
                    assert!(filled < 8 * 1024 * 1024, "socket never backpressured");
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    // ACKs can free space after the first WouldBlock. Require
                    // sustained backpressure before entering the blocking test.
                    if last_progress.elapsed() >= Duration::from_millis(100) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => panic!("prefill failed after {filled} bytes: {error:?}"),
            }
        }
        sender.set_nonblocking(false).unwrap();
        // This timeout is only a fail-safe, much longer than the post-close
        // deadline; a timeout must not masquerade as interruption by close.
        sender
            .set_write_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        drop(sender);
        let data = vec![b'x'; 256 * 1024];
        let writer = socket.clone();
        let (sent, result) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let _ = sent.send(writer.write(&data));
        });
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if socket.0.0.lock().unwrap().writing {
                break;
            }
            assert!(
                Instant::now() < until,
                "no write reservation (prefilled {filled}, result {:?})",
                result.try_recv()
            );
            std::thread::yield_now();
        }
        assert_eq!(socket.write(b"other"), Err(TCP_DIRECTION_BUSY_ERROR));
        assert_eq!(
            result.recv_timeout(Duration::from_millis(50)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout),
            "write completed before close (prefilled {filled})"
        );
        assert!(socket.0.0.lock().unwrap().writing);
        assert!(socket.0.close());
        assert_eq!(
            result.recv_timeout(Duration::from_secs(3)).unwrap(),
            Err(NETWORK_ERROR)
        );
        thread.join().unwrap();
        assert!(!socket.0.0.lock().unwrap().writing);
        drop(peer);
    }

    #[test]
    fn shared_tcp_real_read_error_closes_both_directions() {
        let (socket, mut peer) = pair();
        socket
            .0
            .0
            .lock()
            .unwrap()
            .socket
            .as_ref()
            .unwrap()
            .set_read_timeout(Some(Duration::from_millis(30)))
            .unwrap();
        // The peer deliberately does not write. This yields a genuine OS I/O
        // error, not the language's own resource-limit or value validation.
        assert_eq!(read_bytes(&socket, 1), Err(NETWORK_ERROR));
        assert!(socket.closed());
        assert_eq!(socket.write(b"x"), Err(NETWORK_ERROR));
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn shared_tcp_eof_closes_connection_and_weak_keeps_no_socket() {
        let (socket, peer) = pair();
        let weak = socket.downgrade();
        let alias = socket.clone();
        drop(socket);
        assert!(!alias.0.closed());
        assert_eq!(read_bytes(&alias, 0), Ok(vec![]));
        peer.shutdown(Shutdown::Write).unwrap();
        assert_eq!(read_bytes(&alias, 1), Ok(vec![]));
        assert!(alias.0.closed());
        assert!(matches!(alias.read(1), Err(NETWORK_ERROR)));
        drop(alias);
        assert!(weak.0.upgrade().is_none());
    }

    #[test]
    fn shared_tcp_last_owner_releases_the_connection() {
        let (socket, mut peer) = pair();
        let weak = socket.downgrade();
        let alias = socket.clone();
        drop(socket);
        peer.write_all(b"x").unwrap();
        assert_eq!(read_bytes(&alias, 1), Ok(b"x".to_vec()));
        drop(alias);
        assert!(weak.0.upgrade().is_none());
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn shared_tcp_failed_graph_or_closed_alias_preserves_other_owners() {
        let (socket, mut peer) = pair();
        let weak = socket.downgrade();
        let handle = Handle::new(Object::thread_resource(socket.clone()));
        let record = Handle::new(Object::Record(vec![
            Value::Ref(handle.clone()),
            Value::Ref(handle.clone()),
            Value::Ref(Handle::new(Object::TcpStream(None))),
        ]));
        use super::super::super::thread_transfer::Graph;
        assert!(matches!(
            unsafe { Graph::encode(record.borrowed_word(), StorageKind::Record.element(), true) },
            Err(VALUE_ERROR)
        ));
        assert!(!socket.0.closed());
        assert!(matches!(
            unsafe {
                Graph::encode(
                    handle.borrowed_word(),
                    StorageKind::Reference.element(),
                    false,
                )
            },
            Err(VALUE_ERROR)
        ));
        assert_eq!(socket.write(b"x"), Ok(0));
        let mut data = [0];
        peer.read_exact(&mut data).unwrap();
        assert_eq!(data, *b"x");
        weak.close();
        assert!(socket.0.closed());
        drop(record);
        drop(handle);
        while gc::pending() {
            gc::collect().unwrap();
        }
        assert_eq!(ownership::xb_check_allocations(), 0);
    }
}
