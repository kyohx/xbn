use super::*;
use std::{
    net::TcpListener,
    time::{Duration, Instant},
};

fn pair() -> (TcpConnection, TcpStream) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (socket, _) = listener.accept().unwrap();
    // Only the peer uses a safety timeout; a shared read must not mistake
    // a socket timeout for cancellation by close.
    peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    peer.set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    (TcpConnection::new(socket).unwrap(), peer)
}

fn read_bytes(socket: &TcpConnection, count: Word) -> Result<Vec<u8>, i32> {
    let word = socket.read(count)?;
    let handle = unsafe { Handle::from_owned_word(word) }.unwrap();
    let result = match &*handle.borrow() {
        Object::Bytes(bytes) => bytes.clone(),
        _ => panic!("expected bytes"),
    };
    Ok(result)
}

fn read_waits(socket: &TcpConnection) -> usize {
    socket.0.0.lock().unwrap().read_waits
}

fn wait_reading(socket: &TcpConnection, previous: usize) {
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let waiting = {
            let state = socket.0.0.lock().unwrap();
            state.reading && state.read_waits > previous
        };
        if waiting {
            return;
        }
        assert!(Instant::now() < until, "no read backpressure");
        std::thread::yield_now();
    }
}

#[test]
fn tcp_duplex_leases_and_close() {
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

    let previous = read_waits(&socket);
    let receiver = socket.clone();
    let thread = std::thread::spawn(move || read_bytes(&receiver, 1));
    wait_reading(&socket, previous);
    // A real reading lease is active, not just a worker-start notification.
    assert!(matches!(socket.read(1), Err(TCP_DIRECTION_BUSY_ERROR)));
    assert_eq!(socket.write(b"A"), Ok(0));
    let mut data = [0];
    peer.read_exact(&mut data).unwrap();
    assert_eq!(data, *b"A");
    peer.write_all(b"B").unwrap();
    assert_eq!(thread.join().unwrap(), Ok(b"B".to_vec()));
    assert!(!socket.0.closed());

    let previous = read_waits(&socket);
    let receiver = socket.clone();
    let (sent, result) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        sent.send(read_bytes(&receiver, 1)).unwrap();
    });
    wait_reading(&socket, previous);
    assert_eq!(
        result.recv_timeout(Duration::from_millis(50)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    );
    assert!(socket.0.close());
    assert!(!socket.0.close());
    assert!(socket.0.closed());
    assert_eq!(
        result.recv_timeout(Duration::from_secs(3)).unwrap(),
        Err(NETWORK_ERROR)
    );
    thread.join().unwrap();
    assert!(!socket.0.0.lock().unwrap().reading);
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

fn prefill(socket: &TcpConnection, peer: &TcpStream) -> usize {
    let sender = socket.0.0.lock().unwrap().socket.as_ref().unwrap().clone();
    limit_buffers(&sender, peer);
    // A nonblocking prefill provides an OS-level witness of backpressure;
    // the peer never reads. Small sends also avoid provider limits on
    // very large individual send requests.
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
                // sustained backpressure before starting the shared write.
                if last_progress.elapsed() >= Duration::from_millis(100) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => panic!("prefill failed after {filled} bytes: {error:?}"),
        }
    }
    filled
}

fn chunk(index: usize) -> Vec<u8> {
    (0..32 * 1024)
        .map(|i| ((i + index * 17) % 251) as u8)
        .collect()
}

struct PendingWrite {
    command: std::sync::mpsc::Sender<usize>,
    result: std::sync::mpsc::Receiver<Result<Word, i32>>,
    resume: std::sync::mpsc::Sender<()>,
    thread: std::thread::JoinHandle<()>,
    index: usize,
}

fn begin_pending_write(socket: &TcpConnection) -> PendingWrite {
    let (reached, observation) = std::sync::mpsc::channel();
    let (resume, released) = std::sync::mpsc::channel();
    socket.0.0.lock().unwrap().write_gate = Some(WriteWaitGate {
        reached,
        resume: released,
    });
    let writer = socket.clone();
    let (command, requests) = std::sync::mpsc::channel::<usize>();
    let (sent, result) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        while let Ok(index) = requests.recv() {
            sent.send(writer.write(&chunk(index))).unwrap();
        }
    });

    // Buffering can continue after prefill (e.g. as TCP ACKs arrive).
    // A completed write is progress, not a failure. Observe the real
    // WouldBlock path of the current request before testing its wait.
    for index in 0..256 {
        command.send(index).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            match observation.try_recv() {
                Ok(()) => {
                    assert!(socket.0.0.lock().unwrap().writing);
                    assert_eq!(result.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
                    return PendingWrite {
                        command,
                        result,
                        resume,
                        thread,
                        index,
                    };
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(error) => panic!("wait observation: {error:?}"),
            }
            match result.try_recv() {
                Ok(value) => {
                    assert_eq!(value, Ok(0));
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    panic!("writer disconnected before chunk {index}")
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            assert!(Instant::now() < until, "no progress on chunk {index}");
            std::thread::yield_now();
        }
    }
    panic!("no pending write after 8 MiB of chunked writes");
}

#[test]
fn tcp_write_loop_preserves_partial_progress() {
    use std::cell::Cell;
    use std::collections::VecDeque;
    let data = b"abcdefgh";
    let mut steps = VecDeque::from([
        Ok(3),
        Err(io::ErrorKind::WouldBlock),
        Err(io::ErrorKind::Interrupted),
        Ok(2),
        Err(io::ErrorKind::WouldBlock),
        Ok(3),
    ]);
    let mut attempts = Vec::new();
    let mut written = Vec::new();
    let waits = Cell::new(0);
    let closes = Cell::new(0);
    assert_eq!(
        write_ready(
            data,
            |remaining| {
                attempts.push(remaining.to_vec());
                match steps.pop_front().expect("unexpected write") {
                    Ok(n) => {
                        written.extend_from_slice(&remaining[..n]);
                        Ok(n)
                    }
                    Err(kind) => Err(kind.into()),
                }
            },
            || {
                waits.set(waits.get() + 1);
                Ok(Readiness::Retry)
            },
            || false,
            || closes.set(closes.get() + 1),
        ),
        Ok(0)
    );
    assert!(steps.is_empty());
    assert_eq!(
        attempts,
        [
            b"abcdefgh".as_slice(),
            b"defgh",
            b"defgh",
            b"defgh",
            b"fgh",
            b"fgh"
        ]
    );
    assert_eq!(written, data);
    assert_eq!(waits.get(), 2);
    assert_eq!(closes.get(), 0);
}

#[test]
fn tcp_write_loop_stops_on_close_or_error() {
    use std::cell::Cell;
    for hangup in [false, true] {
        let attempts = Cell::new(0);
        let closes = Cell::new(0);
        assert_eq!(
            write_ready(
                b"abcdef",
                |remaining| {
                    attempts.set(attempts.get() + 1);
                    match attempts.get() {
                        1 => {
                            assert_eq!(remaining, b"abcdef");
                            Ok(2)
                        }
                        2 => {
                            assert_eq!(remaining, b"cdef");
                            Err(io::ErrorKind::WouldBlock.into())
                        }
                        _ => panic!("write retried after close"),
                    }
                },
                || {
                    if hangup {
                        Ok(Readiness::Hangup)
                    } else {
                        Err(NETWORK_ERROR)
                    }
                },
                || false,
                || closes.set(closes.get() + 1),
            ),
            Err(NETWORK_ERROR)
        );
        assert_eq!(attempts.get(), 2);
        assert_eq!(closes.get(), usize::from(hangup));
    }
}

#[test]
fn tcp_write_loop_handles_zero_and_transport_error() {
    use std::cell::Cell;
    for transport_error in [false, true] {
        let attempts = Cell::new(0);
        let closes = Cell::new(0);
        assert_eq!(
            write_ready(
                b"abcdef",
                |remaining| {
                    attempts.set(attempts.get() + 1);
                    match attempts.get() {
                        1 => {
                            assert_eq!(remaining, b"abcdef");
                            Ok(2)
                        }
                        2 => {
                            assert_eq!(remaining, b"cdef");
                            if transport_error {
                                Err(io::ErrorKind::ConnectionReset.into())
                            } else {
                                Ok(0)
                            }
                        }
                        _ => panic!("write retried after transport failure"),
                    }
                },
                || panic!("wait on transport failure"),
                || false,
                || closes.set(closes.get() + 1),
            ),
            Err(NETWORK_ERROR)
        );
        assert_eq!(attempts.get(), 2);
        assert_eq!(closes.get(), 1);
    }
    for closed in [false, true] {
        assert_eq!(
            write_ready(
                b"",
                |_| panic!("empty write reached the socket"),
                || panic!("empty write waited"),
                || closed,
                || panic!("empty write closed the connection"),
            ),
            if closed { Err(NETWORK_ERROR) } else { Ok(0) }
        );
    }
}

#[test]
fn tcp_close_interrupts_write_observed_at_backpressure() {
    let (socket, peer) = pair();
    prefill(&socket, &peer);
    let pending = begin_pending_write(&socket);
    assert_eq!(socket.write(b"other"), Err(TCP_DIRECTION_BUSY_ERROR));
    assert!(socket.0.close());
    pending.resume.send(()).unwrap();
    assert_eq!(
        pending.result.recv_timeout(Duration::from_secs(3)).unwrap(),
        Err(NETWORK_ERROR)
    );
    drop(pending.command);
    pending.thread.join().unwrap();
    assert!(!socket.0.0.lock().unwrap().writing);
    assert_eq!(socket.write(b"after close"), Err(NETWORK_ERROR));
    drop(peer);
}

#[test]
fn tcp_write_resumes_after_backpressure_without_duplicates() {
    let (socket, mut peer) = pair();
    let filled = prefill(&socket, &peer);
    let pending = begin_pending_write(&socket);
    pending.resume.send(()).unwrap();
    let mut prefilled = vec![0; filled];
    peer.read_exact(&mut prefilled).unwrap();
    assert!(prefilled.iter().all(|byte| *byte == b'x'));
    for index in 0..=pending.index {
        let expected = chunk(index);
        let mut received = vec![0; expected.len()];
        peer.read_exact(&mut received).unwrap();
        assert_eq!(received, expected, "chunk {index}");
    }
    assert_eq!(
        pending.result.recv_timeout(Duration::from_secs(3)).unwrap(),
        Ok(0)
    );
    drop(pending.command);
    pending.thread.join().unwrap();
    assert!(!socket.closed());
    assert!(!socket.0.0.lock().unwrap().writing);
}

#[test]
fn tcp_idle_read_waits_across_internal_readiness_timeouts() {
    let (socket, mut peer) = pair();
    let previous = read_waits(&socket);
    let receiver = socket.clone();
    let (sent, result) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        sent.send(read_bytes(&receiver, 1)).unwrap();
    });
    wait_reading(&socket, previous);
    assert_eq!(
        result.recv_timeout(Duration::from_millis(350)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    );
    assert!(!socket.closed());
    peer.write_all(b"K").unwrap();
    assert_eq!(
        result.recv_timeout(Duration::from_secs(3)).unwrap(),
        Ok(b"K".to_vec())
    );
    thread.join().unwrap();
}

#[cfg(unix)]
fn reset_on_drop(peer: &TcpStream) {
    rustix::net::sockopt::set_socket_linger(peer, Some(Duration::ZERO)).unwrap();
}

#[cfg(windows)]
fn reset_on_drop(peer: &TcpStream) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::*;
    let linger = LINGER {
        l_onoff: 1,
        l_linger: 0,
    };
    // SAFETY: peer remains live and linger is a valid SO_LINGER value.
    let status = unsafe {
        setsockopt(
            peer.as_raw_socket() as SOCKET,
            SOL_SOCKET,
            SO_LINGER,
            (&linger as *const LINGER).cast(),
            std::mem::size_of_val(&linger) as i32,
        )
    };
    if status == SOCKET_ERROR {
        panic!("setsockopt(SO_LINGER) failed: {}", unsafe {
            WSAGetLastError()
        });
    }
}

#[test]
fn tcp_real_read_error_closes_both_directions() {
    let (socket, peer) = pair();
    // An abortive peer close yields a genuine transport error, not an
    // internal readiness timeout or the language's resource validation.
    reset_on_drop(&peer);
    drop(peer);
    let receiver = socket.clone();
    let (sent, result) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        sent.send(read_bytes(&receiver, 1)).unwrap();
    });
    assert_eq!(
        result.recv_timeout(Duration::from_secs(3)).unwrap(),
        Err(NETWORK_ERROR)
    );
    thread.join().unwrap();
    assert!(socket.closed());
    assert_eq!(socket.write(b"x"), Err(NETWORK_ERROR));
    assert_eq!(read_bytes(&socket, 1), Err(NETWORK_ERROR));
}

#[test]
fn tcp_eof_closes_connection_and_weak_keeps_no_socket() {
    let (socket, mut peer) = pair();
    let weak = socket.downgrade();
    let alias = socket.clone();
    drop(socket);
    assert!(!alias.0.closed());
    assert_eq!(read_bytes(&alias, 0), Ok(vec![]));
    peer.write_all(b"Z").unwrap();
    peer.shutdown(Shutdown::Write).unwrap();
    assert_eq!(read_bytes(&alias, 1), Ok(b"Z".to_vec()));
    assert_eq!(read_bytes(&alias, 1), Ok(vec![]));
    assert!(alias.0.closed());
    assert!(matches!(alias.read(1), Err(NETWORK_ERROR)));
    drop(alias);
    assert!(weak.0.upgrade().is_none());
}

#[test]
fn tcp_last_owner_releases_the_connection() {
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
fn tcp_failed_graph_or_closed_alias_preserves_other_owners() {
    let (socket, mut peer) = pair();
    let weak = socket.downgrade();
    let handle = Handle::new(Object::thread_resource(socket.clone()));
    let record = Handle::new(Object::Record(vec![
        Value::Ref(handle.clone()),
        Value::Ref(handle.clone()),
        Value::Ref(Handle::new(Object::TcpListener(None))),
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

#[test]
fn released_net_operations_use_the_unified_connection() {
    let (socket, mut peer) = pair();
    let handle = Handle::new(Object::thread_resource(socket.clone()));
    let word = handle.borrowed_word();
    let payload = Handle::new(Object::Bytes(b"A".to_vec()));
    // New generated programs use xb_tcp_op. Older released archives use
    // xb_net_op with the same operation numbers and resource representation.
    assert_eq!(
        dispatch(
            Operation::TcpWrite,
            Arguments(&[word, payload.borrowed_word()])
        ),
        Ok(0)
    );
    let mut received = [0];
    peer.read_exact(&mut received).unwrap();
    assert_eq!(received, *b"A");
    peer.write_all(b"B").unwrap();
    let read = net::dispatch(Operation::TcpRead, Arguments(&[word, 1])).unwrap();
    let read = unsafe { Handle::from_owned_word(read) }.unwrap();
    assert!(matches!(&*read.borrow(), Object::Bytes(data) if data == b"B"));
    assert_eq!(
        net::dispatch(
            Operation::TcpWrite,
            Arguments(&[word, payload.borrowed_word()])
        ),
        Ok(0)
    );
    peer.read_exact(&mut received).unwrap();
    assert_eq!(received, *b"A");
    assert_eq!(
        net::dispatch(Operation::TcpClose, Arguments(&[word])),
        Ok(0)
    );
    assert!(socket.closed());
    assert_eq!(peer.read(&mut received).unwrap(), 0);
    assert_eq!(
        dispatch(
            Operation::TcpWrite,
            Arguments(&[word, payload.borrowed_word()])
        ),
        Err(NETWORK_ERROR)
    );
}
