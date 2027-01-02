//! Portable readiness wait. Preserve the platform flags: accept and connected
//! I/O deliberately interpret simultaneous readiness/error/hang-up differently.
use super::*;
use std::time::Duration;
#[cfg(unix)]
pub(super) use std::os::fd::AsFd as Descriptor;
#[cfg(windows)]
pub(super) use std::os::windows::io::AsRawSocket as Descriptor;

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Read,
    Write,
}

#[cfg(unix)]
type Flags = rustix::event::PollFlags;
#[cfg(windows)]
type Flags = windows_sys::Win32::Networking::WinSock::WSAPOLL_EVENT_FLAGS;

pub(super) struct Events(Flags);

impl Events {
    #[cfg(unix)]
    pub(super) fn readable(&self) -> bool {
        self.0.contains(Flags::IN)
    }
    #[cfg(windows)]
    pub(super) fn readable(&self) -> bool {
        self.0 & windows_sys::Win32::Networking::WinSock::POLLRDNORM != 0
    }
    #[cfg(unix)]
    pub(super) fn hangup(&self) -> bool {
        self.0.contains(Flags::HUP)
    }
    #[cfg(windows)]
    pub(super) fn hangup(&self) -> bool {
        self.0 & windows_sys::Win32::Networking::WinSock::POLLHUP != 0
    }
    #[cfg(unix)]
    pub(super) fn error(&self) -> bool {
        self.0.intersects(Flags::ERR | Flags::NVAL)
    }
    #[cfg(windows)]
    pub(super) fn error(&self) -> bool {
        use windows_sys::Win32::Networking::WinSock::{POLLERR, POLLNVAL};
        self.0 & (POLLERR | POLLNVAL) != 0
    }
}

pub(super) enum Wait {
    TimedOut,
    Interrupted,
    Events(Events),
}

// Round up a sub-millisecond timeout and bound a single OS wait.
pub(super) fn milliseconds(remaining: Duration) -> i32 {
    remaining
        .as_nanos()
        .div_ceil(1_000_000)
        .min(i32::MAX as u128) as i32
}

#[cfg(unix)]
pub(super) fn wait(
    socket: &impl Descriptor,
    direction: Direction,
    remaining: Duration,
) -> Result<Wait, i32> {
    use rustix::event::{PollFd, Timespec, poll};
    let events = match direction {
        Direction::Read => Flags::IN,
        Direction::Write => Flags::OUT,
    };
    let mut fds = [PollFd::new(socket, events)];
    let ms = i64::from(milliseconds(remaining));
    let timeout = Timespec {
        tv_sec: ms / 1000,
        tv_nsec: ((ms % 1000) * 1_000_000) as _,
    };
    match poll(&mut fds, Some(&timeout)) {
        Ok(0) => Ok(Wait::TimedOut),
        Ok(_) => Ok(Wait::Events(Events(fds[0].revents()))),
        Err(rustix::io::Errno::INTR) => Ok(Wait::Interrupted),
        Err(_) => Err(NETWORK_ERROR),
    }
}

#[cfg(windows)]
pub(super) fn wait(
    socket: &impl Descriptor,
    direction: Direction,
    remaining: Duration,
) -> Result<Wait, i32> {
    use windows_sys::Win32::Networking::WinSock::{
        POLLRDNORM, POLLWRNORM, SOCKET_ERROR, WSAEINTR, WSAGetLastError, WSAPOLLFD, WSAPoll,
    };
    let mut fd = WSAPOLLFD {
        fd: socket.as_raw_socket() as _,
        events: match direction {
            Direction::Read => POLLRDNORM,
            Direction::Write => POLLWRNORM,
        },
        revents: 0,
    };
    // SAFETY: the borrowed socket remains live; fd is a fully initialized
    // writable one-element array until WSAPoll returns.
    let status = unsafe { WSAPoll(&mut fd, 1, milliseconds(remaining)) };
    if status == SOCKET_ERROR {
        // SAFETY: read the error immediately on this calling thread.
        if unsafe { WSAGetLastError() } == WSAEINTR {
            return Ok(Wait::Interrupted);
        }
        return Err(NETWORK_ERROR);
    }
    if status == 0 {
        Ok(Wait::TimedOut)
    } else {
        Ok(Wait::Events(Events(fd.revents)))
    }
}
