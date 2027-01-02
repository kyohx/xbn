//! A published listener accepts on demand, without changing its socket mode
//! or keeping a background accept alive after a timeout.
use super::shared_socket::Socket;
use super::socket_readiness::{self, Direction, Wait};
use super::*;
use std::{
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};
use xb_abi::TIMEOUT_ERROR;

pub(in crate::managed) type TcpListenerResource = Socket<TcpListener>;

#[derive(Clone, Copy)]
enum Deadline {
    Infinite,
    Immediate,
    Until(Instant),
}

impl Deadline {
    fn after(seconds: f64) -> Result<Self, i32> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(VALUE_ERROR);
        }
        let duration = Duration::try_from_secs_f64(seconds).map_err(|_| VALUE_ERROR)?;
        if seconds == 0.0 {
            return Ok(Self::Immediate);
        }
        let until = Instant::now().checked_add(duration).ok_or(VALUE_ERROR)?;
        Ok(Self::Until(until))
    }

    fn remaining(self) -> Result<Duration, i32> {
        match self {
            Self::Infinite => Ok(Duration::MAX),
            Self::Immediate => Err(TIMEOUT_ERROR),
            Self::Until(until) => {
                let remaining = until.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    Err(TIMEOUT_ERROR)
                } else {
                    Ok(remaining)
                }
            }
        }
    }

    fn before_attempt(self) -> Result<(), i32> {
        // A zero timeout still makes one nonblocking attempt.
        match self {
            Self::Immediate => Ok(()),
            _ => self.remaining().map(|_| ()),
        }
    }
}

// Readiness does not reserve a particular connection for this caller.
// Preserve a terminal hint until the next accept can examine the socket.
fn wait_hint(wait: Wait) -> Result<bool, i32> {
    match wait {
        Wait::TimedOut | Wait::Interrupted => Ok(false),
        Wait::Events(events) if events.error() || events.hangup() => Ok(true),
        Wait::Events(events) if events.readable() => Ok(false),
        _ => Err(NETWORK_ERROR),
    }
}

impl TcpListenerResource {
    fn local_port(&self) -> Result<u16, i32> {
        self.0
            .with_open(TcpListener::local_addr)?
            .map(|address| address.port())
            .map_err(|_| NETWORK_ERROR)
    }

    fn accept(&self, deadline: Deadline) -> Result<TcpStream, i32> {
        self.accept_with_wait(
            deadline,
            |_| {
                wait_hint(
                    self.0
                        .poll_published(Direction::Read, || deadline.remaining())?,
                )
            },
            |socket| {
                wait_hint(socket_readiness::wait(
                    socket,
                    Direction::Read,
                    Duration::ZERO,
                )?)
            },
        )
    }

    fn accept_with_wait(
        &self,
        deadline: Deadline,
        mut wait: impl FnMut(Duration) -> Result<bool, i32>,
        mut probe_terminal: impl FnMut(&TcpListener) -> Result<bool, i32>,
    ) -> Result<TcpStream, i32> {
        let mut terminal = false;
        loop {
            // The listener is always nonblocking. Publish-close, deadline
            // validation and the successful accept are ordered by this lock.
            // The accepted connection becomes independent when accept succeeds.
            let result = self.0.with_open(|socket| {
                deadline.before_attempt()?;
                let result = socket.accept();
                if terminal
                    && result.as_ref().is_err_and(|error| {
                        matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        )
                    })
                {
                    // Another accept may already have consumed a transient
                    // pending error. Reject a persistent ERR/HUP, not a stale
                    // hint. The zero-time probe never waits under this lock.
                    if !matches!(socket.take_error(), Ok(None)) || probe_terminal(socket)? {
                        return Err(NETWORK_ERROR);
                    }
                }
                Ok(result)
            })??;
            match result {
                Ok((stream, _)) => return Ok(stream),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return Err(NETWORK_ERROR),
            }
            // Close takes precedence if it already removed the listener.
            // Recompute the original remaining time, never extend the deadline.
            let remaining = self.0.with_open(|_| deadline.remaining())??;
            terminal = wait(remaining)?;
        }
    }
}

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    let deadline = match op {
        Operation::TcpAccept => Deadline::Infinite,
        Operation::TcpAcceptTimeout => Deadline::after(f64::from_bits(args.word(1) as u64))?,
        Operation::TcpLocalPort => Deadline::Infinite,
        _ => return Err(VALUE_ERROR),
    };
    let target = args.get(0);
    let listener = target
        .thread_ref::<TcpListenerResource>()
        .ok_or(VALUE_ERROR)?;
    match op {
        Operation::TcpAccept | Operation::TcpAcceptTimeout => {
            TcpConnection::object(listener.accept(deadline)?)
        }
        Operation::TcpLocalPort => Ok(Word::from(listener.local_port()?)),
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, sync::mpsc, thread};

    const TEST_LIMIT: Duration = Duration::from_secs(5);

    fn bound() -> TcpListenerResource {
        TcpListenerResource::new(TcpListener::bind(("127.0.0.1", 0)).unwrap()).unwrap()
    }

    #[test]
    fn timeout_validation_and_rounding() {
        for value in [-1.0, f64::NAN, f64::INFINITY, f64::MAX] {
            assert!(matches!(Deadline::after(value), Err(VALUE_ERROR)));
        }
        assert!(matches!(Deadline::after(0.0), Ok(Deadline::Immediate)));
        assert!(matches!(Deadline::after(0.1), Ok(Deadline::Until(_))));
        assert!(matches!(
            Deadline::after(f64::MIN_POSITIVE),
            Ok(Deadline::Until(_))
        ));
        assert_eq!(socket_readiness::milliseconds(Duration::from_nanos(1)), 1);
        assert_eq!(
            socket_readiness::milliseconds(Duration::from_micros(1001)),
            2
        );
        assert_eq!(socket_readiness::milliseconds(Duration::MAX), i32::MAX);
    }

    #[test]
    fn immediate_timeout_and_expiry_leave_listener_available() {
        let listener = bound();
        let port = listener.local_port().unwrap();
        assert!(matches!(
            listener.accept(Deadline::Immediate),
            Err(TIMEOUT_ERROR)
        ));
        let started = Instant::now();
        assert!(matches!(
            listener.accept(Deadline::after(0.02).unwrap()),
            Err(TIMEOUT_ERROR)
        ));
        assert!(started.elapsed() >= Duration::from_millis(18));
        assert!(started.elapsed() < TEST_LIMIT);
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        // A positive time limit already expired even before the first
        // attempt must not consume the queued connection.
        let expired = Deadline::after(f64::MIN_POSITIVE).unwrap();
        assert!(matches!(listener.accept(expired), Err(TIMEOUT_ERROR)));
        let stream = listener.accept(Deadline::Immediate).unwrap();
        let stream = TcpConnection::new(stream).unwrap();
        client.write_all(b"K").unwrap();
        let data = stream.read(1).unwrap();
        let handle = unsafe { Handle::from_owned_word(data) }.unwrap();
        assert!(matches!(&*handle.borrow(), Object::Bytes(b) if b == b"K"));
        assert!(matches!(
            listener.accept(Deadline::Immediate),
            Err(TIMEOUT_ERROR)
        ));
        drop(client);
        let peer = thread::spawn(move || TcpStream::connect(("127.0.0.1", port)).unwrap());
        drop(listener.accept(Deadline::Infinite).unwrap());
        drop(peer.join().unwrap());
    }

    #[test]
    fn two_accepts_actually_wait_and_retry_after_same_readiness() {
        let listener = bound();
        let port = listener.local_port().unwrap();
        let (parked_tx, parked) = mpsc::channel();
        let (ready_tx, ready) = mpsc::channel();
        let (result_tx, results) = mpsc::channel();
        let mut gates = Vec::new();
        let mut workers = Vec::new();
        for id in 0..2 {
            let (start, start_rx) = mpsc::channel();
            let (resume, resume_rx) = mpsc::channel();
            gates.push((start, resume));
            let listener = listener.clone();
            let (parked_tx, ready_tx, result_tx) =
                (parked_tx.clone(), ready_tx.clone(), result_tx.clone());
            workers.push(thread::spawn(move || {
                let deadline = Deadline::after(5.0).unwrap();
                let mut first = true;
                let mut remaining_first = Duration::ZERO;
                let result = listener.accept_with_wait(
                    deadline,
                    |remaining| {
                        parked_tx.send(id).unwrap();
                        if std::mem::replace(&mut first, false) {
                            remaining_first = remaining;
                            start_rx.recv_timeout(TEST_LIMIT).unwrap();
                            let event = listener
                                .0
                                .poll_published(Direction::Read, || deadline.remaining())?;
                            assert!(matches!(&event, Wait::Events(events) if events.readable()));
                            ready_tx.send(id).unwrap();
                            resume_rx.recv_timeout(TEST_LIMIT).unwrap();
                            wait_hint(event)
                        } else {
                            assert!(remaining <= remaining_first);
                            wait_hint(
                                listener
                                    .0
                                    .poll_published(Direction::Read, || deadline.remaining())?,
                            )
                        }
                    },
                    |_| Ok(false),
                );
                result_tx.send((id, result)).unwrap();
            }));
        }
        let a = parked.recv_timeout(TEST_LIMIT).unwrap();
        let b = parked.recv_timeout(TEST_LIMIT).unwrap();
        assert_ne!(a, b);
        let client_a = TcpStream::connect(("127.0.0.1", port)).unwrap();
        for (start, _) in &gates {
            start.send(()).unwrap();
        }
        assert_ne!(
            ready.recv_timeout(TEST_LIMIT).unwrap(),
            ready.recv_timeout(TEST_LIMIT).unwrap()
        );
        gates[0].1.send(()).unwrap();
        let (winner, accepted_a) = results.recv_timeout(TEST_LIMIT).unwrap();
        assert_eq!(winner, 0);
        let mut accepted_a = accepted_a.unwrap();
        assert_eq!(
            accepted_a.peer_addr().unwrap(),
            client_a.local_addr().unwrap()
        );
        gates[1].1.send(()).unwrap();
        assert_eq!(parked.recv_timeout(TEST_LIMIT).unwrap(), 1);
        let mut client_b = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let (winner, accepted_b) = results.recv_timeout(TEST_LIMIT).unwrap();
        assert_eq!(winner, 1);
        let accepted_b = accepted_b.unwrap();
        assert_eq!(
            accepted_b.peer_addr().unwrap(),
            client_b.local_addr().unwrap()
        );
        listener.close();
        listener.close();
        accepted_a.set_nonblocking(false).unwrap();
        accepted_a.write_all(b"ok").unwrap();
        let mut client_a = client_a;
        client_a.set_read_timeout(Some(TEST_LIMIT)).unwrap();
        let mut bytes = [0; 2];
        client_a.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"ok");
        client_b.write_all(b"still").unwrap();
        let accepted_b = TcpConnection::new(accepted_b).unwrap();
        let mut data: Vec<u8> = Vec::new();
        while data.len() < 5 {
            let word = accepted_b.read((5 - data.len()) as Word).unwrap();
            let h = unsafe { Handle::from_owned_word(word) }.unwrap();
            let value = h.borrow();
            let Object::Bytes(bytes) = &*value else {
                unreachable!()
            };
            assert!(!bytes.is_empty());
            data.extend_from_slice(bytes);
        }
        assert_eq!(data, b"still");
        for worker in workers {
            worker.join().unwrap();
        }
    }

    #[test]
    fn individual_deadlines_and_close_wake_all_waiters() {
        let listener = bound();
        let port = listener.local_port().unwrap();
        let (waiting_tx, waiting) = mpsc::channel();
        let (result_tx, results) = mpsc::channel();
        let mut workers = Vec::new();
        let start = std::sync::Arc::new(std::sync::Barrier::new(3));
        for id in 0..3 {
            let listener = listener.clone();
            let waiting_tx = waiting_tx.clone();
            let result_tx = result_tx.clone();
            let start = start.clone();
            workers.push(thread::spawn(move || {
                start.wait();
                let deadline = match id {
                    0 => Deadline::after(0.5).unwrap(),
                    1 => Deadline::Infinite,
                    _ => Deadline::after(5.0).unwrap(),
                };
                let mut first = true;
                let result = listener.accept_with_wait(
                    deadline,
                    |_remaining| {
                        if std::mem::replace(&mut first, false) {
                            waiting_tx.send(id).unwrap();
                        }
                        wait_hint(
                            listener
                                .0
                                .poll_published(Direction::Read, || deadline.remaining())?,
                        )
                    },
                    |_| Ok(false),
                );
                result_tx.send((id, result)).unwrap();
            }));
        }
        let mut waiting_ids = (0..3)
            .map(|_| waiting.recv_timeout(TEST_LIMIT).unwrap())
            .collect::<Vec<_>>();
        waiting_ids.sort_unstable();
        assert_eq!(waiting_ids, [0, 1, 2]);
        let (id, result) = results.recv_timeout(TEST_LIMIT).unwrap();
        assert_eq!(id, 0);
        assert!(matches!(result, Err(TIMEOUT_ERROR)));
        assert!(results.try_recv().is_err());
        let alias = listener.clone();
        alias.close();
        for _ in 0..2 {
            let (id, result) = results.recv_timeout(TEST_LIMIT).unwrap();
            assert!(matches!(id, 1 | 2));
            assert!(matches!(result, Err(NETWORK_ERROR)));
        }
        assert!(listener.closed());
        assert_eq!(listener.local_port(), Err(NETWORK_ERROR));
        assert!(matches!(
            listener.accept(Deadline::Immediate),
            Err(NETWORK_ERROR)
        ));
        for worker in workers {
            worker.join().unwrap();
        }
        // No accepted stream exists in this case; the port is free after all
        // descriptor leases leave.
        TcpListener::bind(("127.0.0.1", port)).unwrap();
    }

    #[test]
    fn close_and_wait_deadline_share_a_linearization_point() {
        let closed = bound();
        closed.close();
        let result = closed.0.poll_published(Direction::Read, || {
            panic!("closed socket must not evaluate timeout")
        });
        assert!(matches!(result, Err(NETWORK_ERROR)));

        // A blocked deadline check holds the same lock as close. It may
        // return TimeoutError only if the socket was still open there.
        let listener = bound();
        let (entered_tx, entered) = mpsc::channel();
        let (resume, resume_rx) = mpsc::channel();
        let waiter = listener.clone();
        let pending = thread::spawn(move || {
            waiter.0.poll_published(Direction::Read, || {
                entered_tx.send(()).unwrap();
                resume_rx.recv_timeout(TEST_LIMIT).unwrap();
                Err(TIMEOUT_ERROR)
            })
        });
        entered.recv_timeout(TEST_LIMIT).unwrap();
        assert!(listener.0.0.try_lock().is_err());
        let (closing_tx, closing) = mpsc::channel();
        let closer = listener.clone();
        let closing_worker = thread::spawn(move || {
            closing_tx.send(()).unwrap();
            closer.close();
        });
        closing.recv_timeout(TEST_LIMIT).unwrap();
        resume.send(()).unwrap();
        assert!(matches!(pending.join().unwrap(), Err(TIMEOUT_ERROR)));
        closing_worker.join().unwrap();
        assert!(listener.closed());
    }

    #[test]
    fn stale_terminal_hint_retries_but_persistent_terminal_does_not_spin() {
        let listener = bound();
        let mut waits = 0;
        let result = listener.accept_with_wait(
            Deadline::after(1.0).unwrap(),
            |_| {
                waits += 1;
                if waits == 1 {
                    Ok(true)
                } else {
                    listener.close();
                    Err(NETWORK_ERROR)
                }
            },
            |_| Ok(false),
        );
        assert!(matches!(result, Err(NETWORK_ERROR)));
        assert_eq!(waits, 2);
        let listener = bound();
        let mut waits = 0;
        let result = listener.accept_with_wait(
            Deadline::after(1.0).unwrap(),
            |_| {
                waits += 1;
                Ok(true)
            },
            |_| Ok(true),
        );
        assert!(matches!(result, Err(NETWORK_ERROR)));
        assert_eq!(waits, 1);
        assert!(!listener.closed());
    }

    #[test]
    fn deadline_and_close_are_rechecked_before_consuming_ready_connection() {
        let listener = bound();
        let port = listener.local_port().unwrap();
        let (ready_tx, ready) = mpsc::channel();
        let (resume, resume_rx) = mpsc::channel();
        let worker_listener = listener.clone();
        let worker = thread::spawn(move || {
            let deadline = Deadline::after(0.2).unwrap();
            worker_listener.accept_with_wait(
                deadline,
                |_remaining| {
                    ready_tx.send(()).unwrap();
                    resume_rx.recv_timeout(TEST_LIMIT).unwrap();
                    Ok(false)
                },
                |_| Ok(false),
            )
        });
        ready.recv_timeout(TEST_LIMIT).unwrap();
        let client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        thread::sleep(Duration::from_millis(210));
        resume.send(()).unwrap();
        assert!(matches!(worker.join().unwrap(), Err(TIMEOUT_ERROR)));
        // The expired worker must not drain the queue.
        let stream = listener.accept(Deadline::Immediate).unwrap();
        assert_eq!(stream.peer_addr().unwrap(), client.local_addr().unwrap());

        let (ready_tx, ready) = mpsc::channel();
        let (resume, resume_rx) = mpsc::channel();
        let worker_listener = listener.clone();
        let worker = thread::spawn(move || {
            worker_listener.accept_with_wait(
                Deadline::Infinite,
                |_| {
                    ready_tx.send(()).unwrap();
                    resume_rx.recv_timeout(TEST_LIMIT).unwrap();
                    Ok(false)
                },
                |_| Ok(false),
            )
        });
        ready.recv_timeout(TEST_LIMIT).unwrap();
        let _client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        listener.close();
        resume.send(()).unwrap();
        assert!(matches!(worker.join().unwrap(), Err(NETWORK_ERROR)));
    }

    #[test]
    fn listener_cannot_bypass_channel_or_result_encoder_and_weak_does_not_own_it() {
        use super::super::super::thread_transfer::Graph;
        let listener = bound();
        let port = listener.local_port().unwrap();
        let weak = listener.downgrade();
        let h = Handle::new(Object::thread_resource(listener.clone()));
        let r = Handle::new(Object::Record(vec![
            Value::Ref(h.clone()),
            Value::Ref(h.clone()),
        ]));
        assert!(matches!(
            unsafe { Graph::encode(r.borrowed_word(), StorageKind::Record.element(), false) },
            Err(VALUE_ERROR)
        ));
        let graph =
            unsafe { Graph::encode(r.borrowed_word(), StorageKind::Record.element(), true) }
                .unwrap();
        assert_eq!(graph.socket_refs().len(), 1);
        drop(graph);
        drop(r);
        drop(h);
        while gc::pending() {
            gc::collect().unwrap();
        }
        assert!(!listener.closed());
        assert_eq!(ownership::xb_check_allocations(), 0);
        drop(listener);
        assert!(weak.0.upgrade().is_none());
        weak.close();
        TcpListener::bind(("127.0.0.1", port)).unwrap();
    }
}
