use super::*;
use std::net::{TcpListener, TcpStream, UdpSocket};

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    use Operation::*;
    let network_error = |_| NETWORK_ERROR;
    match op {
        TcpConnect | TcpListen | UdpBind => {
            let port = port(args.word(1), op != TcpConnect)?;
            let host = args.text(0);
            let address = (&*host, port);
            match op {
                TcpConnect => {
                    TcpConnection::object(TcpStream::connect(address).map_err(network_error)?)
                }
                TcpListen => {
                    TcpListenerResource::object(TcpListener::bind(address).map_err(network_error)?)
                }
                UdpBind => UdpEndpoint::object(UdpSocket::bind(address).map_err(network_error)?),
                _ => unreachable!(),
            }
        }
        TcpRead | TcpWrite => tcp::dispatch(op, args),
        TcpClose | UdpClose => {
            let value = args.get(0);
            if op == TcpClose {
                if let Some(stream) = value.thread_ref::<TcpConnection>() {
                    stream.close();
                } else if let Some(listener) = value.thread_ref::<TcpListenerResource>() {
                    listener.close();
                } else {
                    return Err(VALUE_ERROR);
                }
            } else {
                value
                    .thread_ref::<UdpEndpoint>()
                    .ok_or(VALUE_ERROR)?
                    .close();
            }
            Ok(0)
        }
        TcpAccept | TcpAcceptTimeout | TcpLocalPort => listener::dispatch(op, args),
        UdpLocalPort | UdpSend | UdpRecv => udp::dispatch(op, args),
        _ => Err(VALUE_ERROR),
    }
}

pub(super) fn port(value: Word, allow_zero: bool) -> Result<u16, i32> {
    let port = u16::try_from(value).map_err(|_| VALUE_ERROR)?;
    if port == 0 && !allow_zero {
        Err(VALUE_ERROR)
    } else {
        Ok(port)
    }
}

pub(super) fn finish_tcp_read(data: &mut Vec<u8>, size: usize) {
    data.truncate(size);
    // Reclaim at least 6 KiB and avoid reallocating ordinary short reads.
    if data.capacity() >= 8 * 1024 && size <= data.capacity() / 4 {
        data.shrink_to_fit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_tcp_reads_give_back_excess_capacity() {
        for (request, size, capacity) in [
            (65_536, 0, 0),
            (65_536, 5, 5),
            (8_192, 2_048, 2_048),
            (8_192, 2_049, 8_192),
            (4_096, 5, 4_096),
            (65_536, 65_536, 65_536),
        ] {
            let mut data = vec![5; request];
            finish_tcp_read(&mut data, size);
            assert_eq!(data.len(), size);
            assert_eq!(data.capacity(), capacity);
            assert!(data.iter().all(|&byte| byte == 5));
        }
    }
}
