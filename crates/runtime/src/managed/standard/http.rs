use super::*;
use std::{
    io::Read,
    time::{Duration, Instant},
};
use ureq::{
    Agent,
    http::{self, HeaderMap, HeaderName, HeaderValue, Method, Request},
    tls::{RootCerts, TlsConfig},
};
use url::Url;

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    if op == Operation::HttpOptions {
        let timeout = args.0.first().copied().unwrap_or(30.0f64.to_bits() as Word);
        let headers = match args.0.get(1) {
            // The signature supplies a live dictionary; retain it as for field assignment.
            Some(&word) => unsafe { Value::copy_from(word, StorageKind::Reference.element()) },
            None => managed(Object::Dict(Dict::strings(Vec::new()))),
        };
        return Ok(record(
            PublicType::Options,
            vec![Value::Word(timeout), headers],
        ));
    }
    let (method, payload) = match op {
        Operation::HttpGet => (Method::GET, false),
        Operation::HttpDelete => (Method::DELETE, false),
        Operation::HttpPost => (Method::POST, true),
        Operation::HttpPut => (Method::PUT, true),
        Operation::HttpPatch => (Method::PATCH, true),
        _ => return Err(VALUE_ERROR),
    };
    let body = payload.then(|| {
        Ref::map(args.get(1), |value| match value {
            Object::Text(text) => text.as_bytes(),
            Object::Bytes(bytes) => bytes.as_slice(),
            _ => unreachable!(),
        })
    });
    let (timeout, mut headers) = if args.0.len() > 1 + usize::from(payload) {
        options(&args, 1 + usize::from(payload))?
    } else {
        (Duration::from_secs(30), HeaderMap::new())
    };
    let started = Instant::now();
    let mut url = Url::parse(&args.text(0)).map_err(|_| NETWORK_ERROR)?;
    for redirects in 0..=10 {
        if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
            return Err(NETWORK_ERROR);
        }
        url.set_fragment(None);
        let remaining = timeout
            .checked_sub(started.elapsed())
            .ok_or(NETWORK_ERROR)?;
        let agent = Agent::config_builder()
            .tls_config(
                TlsConfig::builder()
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(remaining))
            .build()
            .new_agent();
        let mut request = Request::builder().uri(url.as_str()).method(method.clone());
        *request.headers_mut().ok_or(NETWORK_ERROR)? = headers.clone();
        let response = if let Some(data) = body.as_deref() {
            agent.run(request.body(data).map_err(|_| NETWORK_ERROR)?)
        } else {
            agent.run(request.body(()).map_err(|_| NETWORK_ERROR)?)
        }
        .map_err(|_| NETWORK_ERROR)?;
        if method == Method::GET
            && matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308)
            && let Some(location) = response.headers().get(http::header::LOCATION)
        {
            if redirects == 10 {
                return Err(NETWORK_ERROR);
            }
            let next = url
                .join(location.to_str().map_err(|_| NETWORK_ERROR)?)
                .map_err(|_| NETWORK_ERROR)?;
            if url.scheme() == "https" && next.scheme() == "http" {
                return Err(NETWORK_ERROR);
            }
            if url.origin() != next.origin() {
                headers.clear();
            }
            url = next;
            continue;
        }
        let result = into_record(response)?;
        if started.elapsed() >= timeout {
            // The constructed record owns its references even if the deadline wins.
            unsafe { ownership::xb_release(result) };
            return Err(NETWORK_ERROR);
        }
        return Ok(result);
    }
    unreachable!("redirect limit is checked before following a location")
}

fn options(args: &Arguments<'_>, index: usize) -> Result<(Duration, HeaderMap), i32> {
    let value = args.get(index);
    let Object::Record(fields) = &*value else {
        unreachable!()
    };
    let [Value::Word(timeout), Value::Ref(headers)] = fields.as_slice() else {
        unreachable!()
    };
    let timeout =
        Duration::try_from_secs_f64(f64::from_bits(*timeout as u64)).map_err(|_| VALUE_ERROR)?;
    if timeout.is_zero() {
        return Err(VALUE_ERROR);
    }
    let headers = headers.borrow();
    let Object::Dict(headers) = &*headers else {
        unreachable!()
    };
    let mut result = HeaderMap::new();
    for (key, value) in headers.iter() {
        let (Value::Ref(key), Value::Ref(value)) = (key, value) else {
            unreachable!()
        };
        let key = key.borrow();
        let value = value.borrow();
        let (Object::Text(key), Object::Text(value)) = (&*key, &*value) else {
            unreachable!()
        };
        let key = HeaderName::from_bytes(key.as_bytes()).map_err(|_| VALUE_ERROR)?;
        let value = HeaderValue::from_str(value).map_err(|_| VALUE_ERROR)?;
        result.append(key, value);
    }
    Ok((timeout, result))
}

fn into_record(response: http::Response<ureq::Body>) -> Result<Word, i32> {
    let (parts, body) = response.into_parts();
    let headers = parts
        .headers
        .keys()
        .map(|key| {
            let values = parts
                .headers
                .get_all(key)
                .iter()
                .map(|value| {
                    managed(Object::Text(
                        String::from_utf8_lossy(value.as_bytes())
                            .into_owned()
                            .into(),
                    ))
                })
                .collect::<Vec<_>>();
            let len = values.len();
            (
                managed(Object::Text(key.as_str().into())),
                managed(Object::Array(Array {
                    elements: values,
                    shape: vec![len],
                    element_storage: StorageKind::Reference.element().as_leaf(),
                })),
            )
        })
        .collect();
    let mut data = Vec::new();
    body.into_reader()
        .read_to_end(&mut data)
        .map_err(|_| NETWORK_ERROR)?;
    Ok(record(
        PublicType::Response,
        vec![
            Value::Word(parts.status.as_u16().into()),
            managed(Object::Dict(Dict::strings(headers))),
            managed(Object::Bytes(data)),
        ],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn response_copy_keeps_headers_and_bytes_alive_until_the_last_copy_drops() {
        let response = http::Response::builder()
            .status(404)
            .header("x-test", "one")
            .body(ureq::Body::builder().data([0xff]))
            .unwrap();
        let raw = into_record(response).unwrap();
        let original = unsafe { Handle::from_owned_word(raw) }.unwrap();
        let (headers, bytes) = {
            let fields = original.borrow();
            let Object::Record(fields) = &*fields else {
                panic!("expected a response record");
            };
            let [Value::Word(404), Value::Ref(headers), Value::Ref(bytes)] = fields.as_slice()
            else {
                panic!("expected status, headers, and body bytes");
            };
            assert!(matches!(&*headers.borrow(), Object::Dict(_)));
            assert!(matches!(&*bytes.borrow(), Object::Bytes(data) if data == &[0xff]));
            let weak = |handle: &Handle| {
                Rc::downgrade(&*unsafe { ownership::observe(handle.borrowed_word()) })
            };
            (weak(headers), weak(bytes))
        };
        let copy = copy_record(&original);
        drop(original);
        assert_eq!((headers.strong_count(), bytes.strong_count()), (1, 1));
        drop(copy);
        assert_eq!((headers.strong_count(), bytes.strong_count()), (0, 0));
    }
}
