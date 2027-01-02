use super::*;
use std::fs::{File, OpenOptions, TryLockError};
use std::net::{Ipv4Addr, TcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};

fn finish() {
    for _ in 0..10_000 {
        if !gc::pending() {
            return;
        }
        gc::collect().unwrap();
    }
    panic!("collection did not finish");
}

// A Node keeps a resource and an array of Nodes, with one entry pointing back
// to the Node. The test no longer owns the resource when it drops this root.
fn resource_cycle(handle: Handle) -> Handle {
    let nodes = Handle::new(Object::Array(Array {
        elements: vec![],
        shape: vec![1],
        element_storage: StorageKind::Record.element(),
    }));
    let node = Handle::new(Object::Record(vec![
        Value::Ref(handle),
        Value::Ref(nodes.clone()),
    ]));
    assert!(node.tracked && nodes.tracked);
    let mut array = nodes.borrow_mut();
    let Object::Array(a) = &mut *array else {
        unreachable!()
    };
    a.elements.push(Value::Record(node));
    drop(array);
    nodes
}

#[derive(Clone, Copy, Debug)]
enum Disposal {
    LastShare,
    Cycle,
    Explicit,
}
const CASES: [Disposal; 3] = [Disposal::LastShare, Disposal::Cycle, Disposal::Explicit];

fn check_lifetime(
    case: Disposal,
    resource: Handle,
    close: impl Fn(Word),
    released: impl Fn() -> bool,
) {
    assert!(!resource.tracked);
    assert!(!released(), "open resource: {case:?}");
    match case {
        Disposal::LastShare => {
            let alias = resource.clone();
            drop(resource);
            assert!(!released());
            drop(alias);
        }
        Disposal::Cycle => {
            let root = resource_cycle(resource);
            drop(root);
            assert!(
                !released(),
                "cycle still owns the resource before collection"
            );
            finish();
        }
        Disposal::Explicit => {
            let word = resource.borrowed_word();
            let root = resource_cycle(resource);
            close(word);
            assert!(
                released(),
                "close must not wait for unreachable-cycle collection"
            );
            close(word); // idempotent while the wrapper is still reachable
            drop(root);
            finish();
        }
    }
    assert!(released(), "last resource share was not released: {case:?}");
}

#[test]
fn file_releases_its_os_lock_at_close_last_share_or_cycle_collection() {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    for case in CASES {
        let (path, locked) = loop {
            let name = format!(
                "xbn-gc-lock-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let path = std::env::temp_dir().join(name);
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => break (path, file),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("{err}"),
            }
        };
        locked.try_lock().unwrap();
        let probe = File::options().read(true).write(true).open(&path).unwrap();
        let file = Handle::new(Object::File(Some(OpenFile::new(locked, true))));
        check_lifetime(
            case,
            file,
            |w| {
                files::dispatch(Operation::FilesClose, Arguments(&[w])).unwrap();
            },
            || match probe.try_lock() {
                Ok(()) => {
                    probe.unlock().unwrap();
                    true
                }
                Err(TryLockError::WouldBlock) => false,
                Err(TryLockError::Error(err)) => panic!("{err}"),
            },
        );
        drop(probe);
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn loopback_listener_releases_its_port_at_close_last_share_or_cycle_collection() {
    for case in CASES {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let resource = Handle::new(Object::thread_resource(
            TcpListenerResource::new(listener).unwrap(),
        ));
        check_lifetime(
            case,
            resource,
            |w| {
                net::dispatch(Operation::TcpClose, Arguments(&[w])).unwrap();
            },
            || match TcpListener::bind(addr) {
                Ok(_) => true,
                Err(err) if err.kind() == io::ErrorKind::AddrInUse => false,
                Err(err) => panic!("{err}"),
            },
        );
    }
}

#[test]
fn native_result_and_options_records_use_declared_layout_not_ownership_count() {
    finish();
    for ty in [
        PublicType::Options,
        PublicType::Datagram,
        PublicType::ProcessResult,
        PublicType::Response,
        PublicType::Date,
        PublicType::Time,
    ] {
        assert!(ty.gc_leaf(), "{ty:?}");
    }
    let raw = http::dispatch(Operation::HttpOptions, Arguments(&[])).unwrap();
    let original = unsafe { Handle::from_owned_word(raw) }.unwrap();
    let copied = copy_record(&original);
    assert!(original.borrow().gc_slot(1).unwrap() != 0); // owning edge to header dictionary
    assert!(!original.tracked && !copied.tracked);
    drop(original.clone());
    drop(copied.clone());
    assert!(!gc::pending());
    let cycle = resource_cycle(original);
    drop(cycle);
    assert!(gc::pending()); // an actually cyclic record and array remain eligible
    finish();
}
