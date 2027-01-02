//! Each successful syscall exchanges exactly one datagram. Ordinary network
//! errors, including ICMP feedback, do not invalidate an unconnected socket.
use super::shared_socket::{Permit, Socket};
use super::socket_readiness::{self, Direction, Wait};
use super::*;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};

pub(in crate::managed) type UdpEndpoint = Socket<UdpSocket>;

fn terminal_hint(wait: Wait) -> bool {
    matches!(wait, Wait::Events(events) if events.error() || events.hangup())
}

impl Permit<'_, UdpSocket> {
    fn datagram<T>(&self, operation: impl FnMut(&UdpSocket) -> io::Result<T>) -> Result<T, i32> {
        self.retry_datagram(
            operation,
            || self.poll_published().map(terminal_hint),
            |socket| {
                socket_readiness::wait(socket, self.direction, std::time::Duration::ZERO)
                    .map(terminal_hint)
            },
        )
    }

    fn retry_datagram<T>(
        &self,
        mut operation: impl FnMut(&UdpSocket) -> io::Result<T>,
        mut wait: impl FnMut() -> Result<bool, i32>,
        mut probe_terminal: impl FnMut(&UdpSocket) -> Result<bool, i32>,
    ) -> Result<T, i32> {
        let mut terminal = false;
        loop {
            let result = self.connection.with_open(|socket| {
                let result = operation(socket);
                if terminal
                    && result
                        .as_ref()
                        .is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock)
                {
                    // Readiness is only a hint. The other direction may already
                    // have consumed the pending error. Query SO_ERROR and, only
                    // if empty, recheck ERR/HUP with a zero timeout; never wait
                    // under the state lock or spin on a persistent condition.
                    if !matches!(socket.take_error(), Ok(None)) || probe_terminal(socket)? {
                        return Err(NETWORK_ERROR);
                    }
                }
                Ok(result)
            })??;
            match result {
                Ok(value) => return Ok(value),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => terminal = wait()?,
                _ => return Err(NETWORK_ERROR),
            }
        }
    }
}

impl UdpEndpoint {
    fn send(&self, host: &str, port: Word, data: &[u8]) -> Result<(), i32> {
        self.send_resolved(data, || {
            let port = net::port(port, false)?;
            (host, port)
                .to_socket_addrs()
                .map_err(|_| NETWORK_ERROR)?
                .next()
                .ok_or(NETWORK_ERROR)
        })
    }

    fn send_resolved(
        &self,
        data: &[u8],
        resolve: impl FnOnce() -> Result<SocketAddr, i32>,
    ) -> Result<(), i32> {
        let permit = self.0.reserve(Direction::Write)?;
        // std::net::UdpSocket::send_to uses the first resolved address.
        // Keep neither the state lock nor the OS socket while resolving it.
        let address = resolve()?;
        let sent = permit.datagram(|socket| socket.send_to(data, address))?;
        if sent == data.len() {
            Ok(())
        } else {
            Err(NETWORK_ERROR)
        }
    }
    fn recv(&self) -> Result<(Vec<u8>, SocketAddr), i32> {
        let lease = self.0.reserve(Direction::Read)?;
        let mut data = vec![0; 65535];
        let (size, peer) = lease.datagram(|socket| socket.recv_from(&mut data))?;
        data.truncate(size);
        Ok((data, peer))
    }
    fn local_port(&self) -> Result<u16, i32> {
        let addr = self
            .0
            .with_open(UdpSocket::local_addr)?
            .map_err(|_| NETWORK_ERROR)?;
        Ok(addr.port())
    }
}

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    let target = args.get(0);
    let socket = target.thread_ref::<UdpEndpoint>().ok_or(VALUE_ERROR)?;
    match op {
        Operation::UdpLocalPort => Ok(Word::from(socket.local_port()?)),
        Operation::UdpSend => {
            socket.send(&args.text(1), args.word(2), &args.bytes(3))?;
            Ok(0)
        }
        Operation::UdpRecv => {
            let (data, peer) = socket.recv()?;
            Ok(record(
                PublicType::Datagram,
                vec![
                    managed(Object::Bytes(data)),
                    managed(Object::Text(peer.ip().to_string().into())),
                    Value::Word(peer.port().into()),
                ],
            ))
        }
        _ => Err(VALUE_ERROR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        thread,
        time::{Duration, Instant},
    };

    fn bound() -> UdpEndpoint {
        UdpEndpoint::new(UdpSocket::bind(("127.0.0.1", 0)).unwrap()).unwrap()
    }

    fn wait_for_recv(endpoint: &UdpEndpoint) {
        let end = Instant::now() + Duration::from_secs(5);
        while endpoint.0.0.lock().unwrap().read_waits == 0 {
            assert!(Instant::now() < end, "receiver did not reach WouldBlock");
            thread::yield_now();
        }
    }

    #[test]
    fn shared_udp_duplex_preserves_peers_empty_datagrams_and_releases_leases() {
        let endpoint = bound();
        let port = endpoint.local_port().unwrap();
        let receiver = endpoint.clone();
        let worker = thread::spawn(move || receiver.recv());
        wait_for_recv(&endpoint);
        assert_eq!(endpoint.recv(), Err(xb_abi::UDP_DIRECTION_BUSY_ERROR));
        let peer = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let peer_address = peer.local_addr().unwrap();
        let dest = Word::from(peer_address.port());
        let busy = endpoint.0.lease(Direction::Write).unwrap();
        assert_eq!(
            endpoint.send("127.0.0.1", dest, b"wrong"),
            Err(xb_abi::UDP_DIRECTION_BUSY_ERROR)
        );
        drop(busy);
        endpoint.send("127.0.0.1", dest, b"").unwrap();
        let mut buf = [0; 4];
        let (n, source) = peer.recv_from(&mut buf).unwrap();
        assert_eq!((n, source.port()), (0, port));
        peer.send_to(b"", source).unwrap();
        assert_eq!(worker.join().unwrap(), Ok((vec![], peer_address)));
        // The OS rejects an oversized datagram. The send lease is released;
        // neither an error nor an empty receive closed the socket.
        assert_eq!(
            endpoint.send("127.0.0.1", dest, &vec![0; 65536]),
            Err(NETWORK_ERROR)
        );
        assert!(!endpoint.closed());
        endpoint.send("127.0.0.1", dest, b"abcd").unwrap();
        assert_eq!(peer.recv_from(&mut buf).unwrap(), (4, source));
        assert_eq!(&buf, b"abcd");
        peer.send_to(b"A", source).unwrap();
        peer.send_to(b"BC", source).unwrap();
        let mut packets = [endpoint.recv().unwrap(), endpoint.recv().unwrap()];
        packets.sort_unstable();
        assert_eq!(
            packets,
            [
                (b"A".to_vec(), peer_address),
                (b"BC".to_vec(), peer_address)
            ]
        );
    }

    #[test]
    fn close_interrupts_real_udp_receive_without_injecting_a_datagram() {
        let endpoint = bound();
        let weak = endpoint.downgrade();
        let reader = endpoint.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || tx.send(reader.recv()).unwrap());
        wait_for_recv(&endpoint);
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(220)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
        endpoint.close();
        assert!(endpoint.closed());
        weak.close(); // Idempotent on any alias.
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            Err(NETWORK_ERROR)
        );
        worker.join().unwrap();
        assert_eq!(endpoint.send("127.0.0.1", 0, b""), Err(NETWORK_ERROR));
        assert_eq!(endpoint.local_port(), Err(NETWORK_ERROR));
        drop(endpoint);
        assert!(weak.0.upgrade().is_none());
    }

    #[test]
    fn close_during_udp_write_wait_prevents_a_late_send() {
        use super::super::shared_socket::WriteWaitGate;
        use std::sync::mpsc;
        let endpoint = bound();
        let (tx, reached) = mpsc::channel();
        let (resume, rx) = mpsc::channel();
        endpoint.0.0.lock().unwrap().write_gate = Some(WriteWaitGate {
            reached: tx,
            resume: rx,
        });
        let sender = endpoint.clone();
        let worker = thread::spawn(move || {
            let permit = sender.0.reserve(Direction::Write).unwrap();
            let mut attempts = 0;
            // There is no portable way to fill a loopback UDP send buffer.
            // Inject only the initial WouldBlock; use the actual OS wait and
            // production close checkpoint before the syscall would be retried.
            let result: Result<(), i32> = permit.datagram(|_| {
                attempts += 1;
                Err(io::ErrorKind::WouldBlock.into())
            });
            (result, attempts)
        });
        reached.recv_timeout(Duration::from_secs(5)).unwrap();
        endpoint.close();
        resume.send(()).unwrap();
        assert_eq!(worker.join().unwrap(), (Err(NETWORK_ERROR), 1));
    }

    #[test]
    fn terminal_hint_retries_once_and_keeps_udp_open() {
        let endpoint = bound();
        let permit = endpoint.0.reserve(Direction::Read).unwrap();
        for outcome in [
            Ok(0),
            Err(io::ErrorKind::ConnectionReset),
            Err(io::ErrorKind::WouldBlock),
        ] {
            let mut attempts = 0;
            let mut waits = 0;
            let mut probes = 0;
            let result = permit.retry_datagram(
                |_| {
                    attempts += 1;
                    if attempts == 1 {
                        Err(io::ErrorKind::WouldBlock.into())
                    } else {
                        outcome.map_err(io::Error::from)
                    }
                },
                || {
                    waits += 1;
                    Ok(true)
                },
                |_| {
                    probes += 1;
                    Ok(true) // persistent ERR/HUP
                },
            );
            assert_eq!(
                probes,
                usize::from(outcome == Err(io::ErrorKind::WouldBlock))
            );
            assert_eq!(result, outcome.map_err(|_| NETWORK_ERROR));
            assert_eq!((attempts, waits), (2, 1));
            assert!(!endpoint.closed());
        }
    }

    #[test]
    fn consumed_udp_error_resumes_waiting_and_receives_the_next_datagram() {
        let endpoint = bound();
        let dst = ("127.0.0.1", endpoint.local_port().unwrap());
        let peer = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let permit = endpoint.0.reserve(Direction::Read).unwrap();
        let mut data = [0u8; 16];
        let (mut waits, mut probes) = (0, 0);
        let result = permit.retry_datagram(
            |socket| socket.recv_from(&mut data),
            || {
                waits += 1;
                match waits {
                    1 => Ok(true), // Earlier hint, no longer present on the socket.
                    2 => {
                        peer.send_to(b"next", dst).unwrap();
                        permit.poll_published().map(terminal_hint)
                    }
                    _ => panic!("unexpected wait"),
                }
            },
            |socket| {
                probes += 1;
                socket_readiness::wait(socket, Direction::Read, Duration::ZERO).map(terminal_hint)
            },
        );
        assert_eq!(result, Ok((4, peer.local_addr().unwrap())));
        assert_eq!(&data[..4], b"next");
        assert_eq!((waits, probes), (2, 1));
        assert!(!endpoint.closed());
    }

    #[test]
    fn close_during_resolution_releases_port_and_never_sends() {
        use std::sync::mpsc;
        let endpoint = bound();
        let port = endpoint.local_port().unwrap();
        let peer = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let dst = peer.local_addr().unwrap();
        let (tx, resolving) = mpsc::sync_channel(0);
        let (resume, rx) = mpsc::sync_channel(0);
        let sender = endpoint.clone();
        let worker = thread::spawn(move || {
            sender.send_resolved(b"unexpected", || {
                tx.send(()).unwrap();
                rx.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(dst)
            })
        });
        resolving.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            endpoint.send("127.0.0.1", dst.port().into(), b"x"),
            Err(xb_abi::UDP_DIRECTION_BUSY_ERROR)
        );
        endpoint.close();
        let _rebound = UdpSocket::bind(("127.0.0.1", port)).unwrap();
        resume.send(()).unwrap();
        assert_eq!(worker.join().unwrap(), Err(NETWORK_ERROR));
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            peer.recv_from(&mut [0; 16]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn udp_cannot_bypass_the_channel_or_result_encoder() {
        use super::super::super::thread_transfer::Graph;
        let endpoint = bound();
        let handle = Handle::new(Object::thread_resource(endpoint.clone()));
        let record = Handle::new(Object::Record(vec![
            Value::Ref(handle.clone()),
            Value::Ref(handle.clone()),
        ]));
        let word = record.borrowed_word();
        assert!(matches!(
            unsafe { Graph::encode(word, StorageKind::Record.element(), false) },
            Err(VALUE_ERROR)
        ));
        let graph = unsafe { Graph::encode(word, StorageKind::Record.element(), true) }.unwrap();
        assert_eq!(
            graph.socket_refs().len(),
            1,
            "graph aliases must be deduplicated"
        );
        drop(graph);
        drop(record);
        drop(handle);
        while gc::pending() {
            gc::collect().unwrap();
        }
        assert!(!endpoint.closed());
        assert_eq!(ownership::xb_check_allocations(), 0);
    }

    #[test]
    fn last_udp_owner_releases_the_os_port_and_weak_failure_does_not_retain_it() {
        let endpoint = bound();
        let port = endpoint.local_port().unwrap();
        let weak = endpoint.downgrade();
        let alias = endpoint.clone();
        drop(endpoint);
        assert_eq!(alias.local_port(), Ok(port));
        assert!(UdpSocket::bind(("127.0.0.1", port)).is_err());
        drop(alias);
        weak.close();
        assert!(weak.0.upgrade().is_none());
        UdpSocket::bind(("127.0.0.1", port)).unwrap();
    }
}
