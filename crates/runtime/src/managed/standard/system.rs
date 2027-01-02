use super::*;
use std::{
    collections::HashMap,
    env,
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

#[derive(Clone)]
struct EnvironmentChange {
    name: String,
    value: Option<String>,
}

/// An owned copy of XBN environment changes. Only strings and tombstones cross
/// the worker boundary, never a borrow of another thread's map.
pub(in crate::managed) struct ThreadEnvironment(HashMap<String, EnvironmentChange>);

// Initialize before the generated main body. Each thread caches the same
// immutable Instant in TLS so repeated reads keep the existing fast path.
static PROCESS_START: OnceLock<Instant> = OnceLock::new();

thread_local! {
    // A timed-out DNS resolver may still be reading the host environment.
    // Keep language changes local and pass them explicitly to child processes.
    static ENVIRONMENT: RefCell<HashMap<String, EnvironmentChange>> = RefCell::default();
    static START: Instant = *PROCESS_START.get_or_init(Instant::now);
}

pub(in crate::managed) fn thread_environment() -> ThreadEnvironment {
    ENVIRONMENT.with(|environment| ThreadEnvironment(environment.borrow().clone()))
}

pub(in crate::managed) fn install_thread_environment(environment: ThreadEnvironment) {
    ENVIRONMENT.with(|current| *current.borrow_mut() = environment.0);
}

#[unsafe(no_mangle)]
pub extern "C" fn xb_start_clock() {
    START.with(|_| {});
}

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    match op {
        Operation::SystemOs => Ok(text(env::consts::OS)),
        Operation::SystemMonotonic => START
            .with(|start| Word::try_from(start.elapsed().as_nanos()).map_err(|_| SIZE_OVERFLOW)),
        Operation::SystemRun => run(args),
        _ => Err(VALUE_ERROR),
    }
}

// A separate entry keeps blocking and duration conversion off existing system calls.
pub(super) fn sleep(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    if op != Operation::SystemSleep {
        return Err(VALUE_ERROR);
    }
    let mut remaining = sleep_duration(f64::from_bits(args.word(0) as u64))?;
    // OS timers need not represent the full range of Rust's Duration.
    const MAX_WAIT: Duration = Duration::from_secs(24 * 60 * 60);
    while !remaining.is_zero() {
        let wait = remaining.min(MAX_WAIT);
        std::thread::sleep(wait);
        remaining -= wait;
    }
    Ok(0)
}

/// Round a positive wait up to a whole nanosecond, never down to zero.
fn sleep_duration(seconds: f64) -> Result<Duration, i32> {
    if seconds == 0.0 {
        return Ok(Duration::ZERO); // Includes -0.0.
    }
    let duration = Duration::try_from_secs_f64(seconds).map_err(|_| VALUE_ERROR)?;
    let fraction = seconds.fract();
    // The checked conversion rounds to nearest. A rounded-up whole second
    // already suffices. Otherwise compare the exact fractional nanoseconds
    // with the rounded count using a single fused multiply-add.
    if duration.as_secs() == seconds as u64
        && fraction.mul_add(1e9, -f64::from(duration.subsec_nanos())) > 0.0
    {
        Ok(duration + Duration::from_nanos(1))
    } else {
        Ok(duration)
    }
}

pub(super) fn environment(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    if op == Operation::EnvArgs {
        return env::args_os()
            .skip(1)
            .map(|arg| arg.into_string().map_err(|_| VALUE_ERROR))
            .collect::<Result<Vec<_>, _>>()
            .map(strings);
    }
    let name = args.text(0);
    if name.is_empty() || name.contains(['=', '\0']) {
        return Err(VALUE_ERROR);
    }
    let key = if cfg!(windows) {
        name.to_uppercase()
    } else {
        name.to_string()
    };
    ENVIRONMENT.with(|environment| match op {
        Operation::EnvGet => {
            let environment = environment.borrow();
            let value = if let Some(change) = environment.get(&key) {
                change.value.clone()
            } else {
                env::var_os(&*name)
                    .map(|value| value.into_string().map_err(|_| VALUE_ERROR))
                    .transpose()?
            };
            Ok(optional(
                value.map(|value| managed(Object::Text(value.into()))),
            ))
        }
        Operation::EnvSet | Operation::EnvUnset => {
            let value = if op == Operation::EnvSet {
                let value = args.text(1);
                if value.contains('\0') {
                    return Err(VALUE_ERROR);
                }
                Some(value.to_string())
            } else {
                None
            };
            environment.borrow_mut().insert(
                key,
                EnvironmentChange {
                    name: name.to_string(),
                    value,
                },
            );
            Ok(0)
        }
        _ => Err(VALUE_ERROR),
    })
}

fn run(args: Arguments<'_>) -> Result<Word, i32> {
    let mut command = Command::new(&*args.text(0));
    ENVIRONMENT.with(|environment| {
        for change in environment.borrow().values() {
            if let Some(value) = &change.value {
                command.env(&change.name, value);
            } else {
                command.env_remove(&change.name);
            }
        }
    });
    let array = args.get(1);
    let Object::Array(array) = &*array else {
        unreachable!()
    };
    for item in &array.elements {
        let Value::Ref(value) = item else {
            unreachable!()
        };
        let value = value.borrow();
        let Object::Text(text) = &*value else {
            unreachable!()
        };
        command.arg(text.as_str());
    }
    let data = (args.0.len() == 3).then(|| args.bytes(2));
    let mut child = command
        .stdin(if data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| PROCESS_ERROR)?;
    let output = if let Some(data) = data.as_deref() {
        let mut stdin = child.stdin.take().expect("piped stdin");
        std::thread::scope(|scope| {
            let writer = match std::thread::Builder::new()
                .spawn_scoped(scope, move || stdin.write_all(data))
            {
                Ok(writer) => writer,
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(PROCESS_ERROR);
                }
            };
            let output = child.wait_with_output();
            writer
                .join()
                .map_err(|_| PROCESS_ERROR)?
                .map_err(|_| PROCESS_ERROR)?;
            output.map_err(|_| PROCESS_ERROR)
        })?
    } else {
        child.wait_with_output().map_err(|_| PROCESS_ERROR)?
    };
    Ok(record(
        PublicType::ProcessResult,
        vec![
            Value::Nullable(
                output
                    .status
                    .code()
                    .map(|code| Handle::new(Object::Optional(Value::Word(Word::from(code))))),
            ),
            managed(Object::Bytes(output.stdout)),
            managed(Object::Bytes(output.stderr)),
        ],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_environment_is_a_snapshot() {
        let key = "XBN_TEST_THREAD_ENV".to_owned();
        let removed = "XBN_TEST_REMOVED_ENV".to_owned();
        ENVIRONMENT.with(|env| {
            let mut env = env.borrow_mut();
            env.insert(
                key.clone(),
                EnvironmentChange {
                    name: key.clone(),
                    value: Some("before".into()),
                },
            );
            env.insert(
                removed.clone(),
                EnvironmentChange {
                    name: removed.clone(),
                    value: None,
                },
            );
        });
        let snapshot = thread_environment();
        ENVIRONMENT.with(|env| {
            env.borrow_mut().get_mut(&key).unwrap().value = Some("after".into());
        });
        let child_key = key.clone();
        std::thread::spawn(move || {
            install_thread_environment(snapshot);
            ENVIRONMENT.with(|env| {
                let mut env = env.borrow_mut();
                assert_eq!(env[&child_key].value.as_deref(), Some("before"));
                assert_eq!(env[&removed].value, None);
                env.get_mut(&child_key).unwrap().value = Some("worker".into());
            });
        })
        .join()
        .unwrap();
        ENVIRONMENT.with(|env| {
            assert_eq!(env.borrow()[&key].value.as_deref(), Some("after"));
            env.borrow_mut().clear();
        });
    }

    #[test]
    fn worker_clock_uses_process_origin() {
        xb_start_clock();
        let origin = START.with(|start| *start);
        let worker_origin = std::thread::spawn(|| START.with(|start| *start))
            .join()
            .unwrap();
        assert_eq!(origin, worker_origin);
    }

    #[test]
    fn sleep_rounds_up_without_waiting_at_the_boundaries() {
        let nanos = Duration::from_nanos;
        assert_eq!(sleep_duration(-0.0), Ok(Duration::ZERO));
        assert_eq!(sleep_duration(f64::from_bits(1)), Ok(nanos(1)));
        assert_eq!(sleep_duration(0.5), Ok(nanos(500_000_000)));
        assert_eq!(
            sleep_duration(1.0 - f64::EPSILON),
            Ok(Duration::from_secs(1))
        );
        // The float immediately above an exact nanosecond count rounds up.
        assert_eq!(sleep_duration(0.5_f64.next_up()), Ok(nanos(500_000_001)));
        let limit = 2.0_f64.powi(64);
        assert_eq!(
            sleep_duration(limit.next_down()),
            Ok(Duration::from_secs(u64::MAX - 2047))
        );
        for s in [
            -f64::from_bits(1),
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            limit,
            f64::MAX,
        ] {
            assert_eq!(sleep_duration(s), Err(VALUE_ERROR));
        }
    }
}
