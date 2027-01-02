use super::*;
use std::{
    io::Read,
    net::{TcpListener, TcpStream, UdpSocket},
};

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    use Operation::*;
    let network_error = |_| NETWORK_ERROR;
    match op {
        TcpConnect | TcpListen | UdpBind => {
            let port = port(args.word(1), op != TcpConnect)?;
            let host = args.text(0);
            let address = (&*host, port);
            let socket = match op {
                TcpConnect => {
                    Object::TcpStream(Some(TcpStream::connect(address).map_err(network_error)?))
                }
                TcpListen => {
                    Object::TcpListener(Some(TcpListener::bind(address).map_err(network_error)?))
                }
                UdpBind => {
                    Object::UdpSocket(Some(UdpSocket::bind(address).map_err(network_error)?))
                }
                _ => unreachable!(),
            };
            Ok(object(socket))
        }
        TcpRead => {
            let count = u64::try_from(args.word(1)).map_err(|_| VALUE_ERROR)?;
            let mut target = args.get_mut(0);
            let Object::TcpStream(stream) = &mut *target else {
                unreachable!()
            };
            let stream = stream.as_mut().ok_or(NETWORK_ERROR)?;
            let mut data = vec![0; count.min(64 * 1024) as usize];
            if !data.is_empty() {
                let size = loop {
                    match stream.read(&mut data) {
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        result => break result.map_err(network_error)?,
                    }
                };
                finish_tcp_read(&mut data, size);
            }
            Ok(bytes(data))
        }
        TcpWrite => {
            let mut target = args.get_mut(0);
            let Object::TcpStream(stream) = &mut *target else {
                unreachable!()
            };
            stream
                .as_mut()
                .ok_or(NETWORK_ERROR)?
                .write_all(&args.bytes(1))
                .map(|_| 0)
                .map_err(network_error)
        }
        TcpClose | UdpClose => {
            match &mut *args.get_mut(0) {
                Object::TcpStream(stream) => {
                    stream.take();
                }
                Object::TcpListener(listener) => {
                    listener.take();
                }
                Object::UdpSocket(socket) => {
                    socket.take();
                }
                _ => unreachable!(),
            }
            Ok(0)
        }
        TcpAccept | TcpLocalPort => {
            let target = args.get(0);
            let Object::TcpListener(listener) = &*target else {
                unreachable!()
            };
            let listener = listener.as_ref().ok_or(NETWORK_ERROR)?;
            if op == TcpAccept {
                let (stream, _) = listener.accept().map_err(network_error)?;
                Ok(object(Object::TcpStream(Some(stream))))
            } else {
                Ok(Word::from(
                    listener.local_addr().map_err(network_error)?.port(),
                ))
            }
        }
        UdpLocalPort | UdpSend | UdpRecv => {
            let target = args.get(0);
            let Object::UdpSocket(socket) = &*target else {
                unreachable!()
            };
            let socket = socket.as_ref().ok_or(NETWORK_ERROR)?;
            match op {
                UdpLocalPort => Ok(Word::from(
                    socket.local_addr().map_err(network_error)?.port(),
                )),
                UdpSend => {
                    let port = port(args.word(2), false)?;
                    let host = args.text(1);
                    let data = args.bytes(3);
                    let sent = socket
                        .send_to(&data, (&*host, port))
                        .map_err(network_error)?;
                    if sent != data.len() {
                        return Err(NETWORK_ERROR);
                    }
                    Ok(0)
                }
                UdpRecv => {
                    let mut data = vec![0; 65535];
                    let (size, peer) = socket.recv_from(&mut data).map_err(network_error)?;
                    data.truncate(size);
                    Ok(record(
                        PublicType::Datagram,
                        vec![
                            managed(Object::Bytes(data)),
                            managed(Object::Text(peer.ip().to_string().into())),
                            Value::Word(peer.port().into()),
                        ],
                    ))
                }
                _ => unreachable!(),
            }
        }
        _ => Err(VALUE_ERROR),
    }
}

fn port(value: Word, allow_zero: bool) -> Result<u16, i32> {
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
