//! TCP EOF and transport errors terminate the connection in both directions.
use super::shared_socket::{Lease, Socket};
use super::socket_readiness::{Direction, Wait};
use super::*;
use std::{io::Read, net::TcpStream};

#[cfg(test)]
use {super::shared_socket::WriteWaitGate, std::net::Shutdown, xb_abi::TCP_DIRECTION_BUSY_ERROR};

pub(in crate::managed) type TcpConnection = Socket<TcpStream>;

#[derive(Clone, Copy)]
enum Readiness {
    Retry,
    Hangup,
}

impl Lease<'_, TcpStream> {
    fn wait_ready(&self) -> Result<Readiness, i32> {
        match self.permit.poll(&self.socket) {
            Ok(Wait::Events(events)) if events.error() => {}
            Ok(Wait::Events(events)) if events.hangup() => return Ok(Readiness::Hangup),
            Ok(_) => return Ok(Readiness::Retry),
            Err(_) => {}
        }
        self.permit.connection.close();
        Err(NETWORK_ERROR)
    }
}

impl TcpConnection {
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

// The released net operation entry also delegates here for existing archives.
pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    let target = args.get(0);
    let socket = target.thread_ref::<TcpConnection>().ok_or(VALUE_ERROR)?;
    match op {
        Operation::TcpRead => socket.read(args.word(1)),
        Operation::TcpWrite => socket.write(&args.bytes(1)),
        _ => Err(VALUE_ERROR),
    }
}

#[cfg(test)]
mod tests;
