//! A timed accept uses readiness waiting, not a background accept that could
//! consume a connection after the caller has timed out.
use super::*;
use std::{
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};
use xb_abi::TIMEOUT_ERROR;

struct Nonblocking<'a> {
    listener: &'a mut Option<TcpListener>,
    active: bool,
}

impl<'a> Nonblocking<'a> {
    fn enter(listener: &'a mut Option<TcpListener>) -> Result<Self, i32> {
        let socket = listener.as_ref().ok_or(NETWORK_ERROR)?;
        if socket.set_nonblocking(true).is_err() {
            if socket.set_nonblocking(false).is_err() {
                listener.take();
            }
            return Err(NETWORK_ERROR);
        }
        Ok(Self {
            listener,
            active: true,
        })
    }

    fn socket(&self) -> &TcpListener {
        self.listener.as_ref().unwrap()
    }

    fn restore(&mut self) -> Result<(), i32> {
        if !std::mem::replace(&mut self.active, false) {
            return Ok(());
        }
        if self.socket().set_nonblocking(false).is_err() {
            // Never leave a valid XBN listener in an unexpected I/O mode.
            self.listener.take();
            return Err(NETWORK_ERROR);
        }
        Ok(())
    }
}

impl Drop for Nonblocking<'_> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn timeout_deadline(seconds: f64) -> Result<Instant, i32> {
    if !seconds.is_finite() || seconds < 0.0 {
        return Err(VALUE_ERROR);
    }
    let duration = Duration::try_from_secs_f64(seconds).map_err(|_| VALUE_ERROR)?;
    Instant::now().checked_add(duration).ok_or(VALUE_ERROR)
}

fn accept(listener: &TcpListener, until: Instant) -> Result<TcpStream, i32> {
    let mut first = true;
    loop {
        if !first && Instant::now() >= until {
            return Err(TIMEOUT_ERROR);
        }
        first = false;
        match listener.accept() {
            Ok((stream, _)) => {
                // Inheritance of nonblocking mode differs between OSes.
                stream.set_nonblocking(false).map_err(|_| NETWORK_ERROR)?;
                return Ok(stream);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return Err(NETWORK_ERROR),
        }
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(TIMEOUT_ERROR);
        }
        wait_readable(listener, remaining)?;
        // Readiness is a hint: a queued connection can disappear before accept.
        // Always retry nonblocking, and never reset the original deadline.
    }
}

// poll/WSAPoll take bounded millisecond timeouts on some supported systems.
// Round up so a sub-millisecond wait does not become a busy poll.
fn wait_milliseconds(remaining: Duration) -> i32 {
    remaining
        .as_nanos()
        .div_ceil(1_000_000)
        .min(i32::MAX as u128) as i32
}

#[cfg(unix)]
fn wait_readable(listener: &TcpListener, remaining: Duration) -> Result<(), i32> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let ms = i64::from(wait_milliseconds(remaining));
    let timeout = Timespec {
        tv_sec: ms / 1000,
        tv_nsec: ((ms % 1000) * 1_000_000) as _,
    };
    let mut fds = [PollFd::new(listener, PollFlags::IN)];
    match poll(&mut fds, Some(&timeout)) {
        Ok(0) | Err(rustix::io::Errno::INTR) => Ok(()),
        Ok(_) if fds[0].revents().contains(PollFlags::IN) => Ok(()),
        _ => Err(NETWORK_ERROR),
    }
}

#[cfg(windows)]
fn wait_readable(listener: &TcpListener, remaining: Duration) -> Result<(), i32> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        POLLRDNORM, SOCKET_ERROR, WSAEINTR, WSAGetLastError, WSAPOLLFD, WSAPoll,
    };
    let mut fd = WSAPOLLFD {
        fd: listener.as_raw_socket() as _,
        events: POLLRDNORM,
        revents: 0,
    };
    // SAFETY: the borrowed listener keeps the socket live, fd is a fully
    // initialized one-element writable array for the duration of WSAPoll.
    let status = unsafe { WSAPoll(&mut fd, 1, wait_milliseconds(remaining)) };
    if status == SOCKET_ERROR {
        // SAFETY: read the last Winsock error immediately on the calling thread.
        if unsafe { WSAGetLastError() } == WSAEINTR {
            return Ok(());
        }
        return Err(NETWORK_ERROR);
    }
    if status == 0 || fd.revents & POLLRDNORM != 0 {
        Ok(())
    } else {
        Err(NETWORK_ERROR)
    }
}

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    if op != Operation::TcpAcceptTimeout {
        return Err(VALUE_ERROR);
    }
    let until = timeout_deadline(f64::from_bits(args.word(1) as u64))?;
    let mut target = args.get_mut(0);
    let Object::TcpListener(listener) = &mut *target else {
        return Err(VALUE_ERROR);
    };
    let mut mode = Nonblocking::enter(listener)?;
    let result = accept(mode.socket(), until);
    mode.restore()?;
    Ok(object(Object::TcpStream(Some(result?))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_validation_and_rounding() {
        for value in [-1.0, f64::NAN, f64::INFINITY, f64::MAX] {
            assert_eq!(timeout_deadline(value), Err(VALUE_ERROR));
        }
        assert!(timeout_deadline(0.0).is_ok());
        assert!(timeout_deadline(0.1).is_ok());
        assert_eq!(wait_milliseconds(Duration::from_nanos(1)), 1);
        assert_eq!(wait_milliseconds(Duration::from_micros(1001)), 2);
        assert_eq!(wait_milliseconds(Duration::MAX), i32::MAX);
    }

    #[test]
    fn zero_timeout_and_expiry_preserve_listener_and_blocking_mode() {
        let mut listener = Some(TcpListener::bind(("127.0.0.1", 0)).unwrap());
        let addr = listener.as_ref().unwrap().local_addr().unwrap();
        {
            let mut mode = Nonblocking::enter(&mut listener).unwrap();
            assert!(matches!(
                accept(mode.socket(), timeout_deadline(0.0).unwrap()),
                Err(TIMEOUT_ERROR)
            ));
            let started = Instant::now();
            assert!(matches!(
                accept(mode.socket(), timeout_deadline(0.02).unwrap()),
                Err(TIMEOUT_ERROR)
            ));
            assert!(started.elapsed() >= Duration::from_millis(18));
            assert!(started.elapsed() < Duration::from_secs(3));
            mode.restore().unwrap();
        }
        let peer = TcpStream::connect(addr).unwrap();
        {
            let mut mode = Nonblocking::enter(&mut listener).unwrap();
            let stream = accept(mode.socket(), timeout_deadline(0.0).unwrap()).unwrap();
            mode.restore().unwrap();
            drop(stream);
        }
        drop(peer);
        // No queued connection remains. A delayed connection proves the
        // original blocking accept still waits after the timed calls.
        let peer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            TcpStream::connect(addr).unwrap()
        });
        let (stream, _) = listener.as_ref().unwrap().accept().unwrap();
        drop(stream);
        drop(peer.join().unwrap());
    }

    #[test]
    fn positive_timeout_waits_for_arrival_and_returns_blocking_stream() {
        let mut listener = Some(TcpListener::bind(("127.0.0.1", 0)).unwrap());
        let addr = listener.as_ref().unwrap().local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(25));
            let mut stream = TcpStream::connect(addr).unwrap();
            std::thread::sleep(Duration::from_millis(25));
            stream.write_all(b"K").unwrap();
        });
        let mut mode = Nonblocking::enter(&mut listener).unwrap();
        let mut stream = accept(mode.socket(), timeout_deadline(5.0).unwrap()).unwrap();
        mode.restore().unwrap();
        // A nonblocking accepted socket would return WouldBlock before the
        // delayed write. The explicit blocking-mode restoration prevents it.
        use std::io::Read;
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut data = [0];
        stream.read_exact(&mut data).unwrap();
        assert_eq!(data, *b"K");
        peer.join().unwrap();
    }
}
