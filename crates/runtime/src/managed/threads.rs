//! Independent XBN worker heaps and bounded, directional channels.
use super::thread_transfer::Graph;
use super::*;
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};
use xb_abi::{
    EOF_ERROR, EXCEPTION_SIGNAL, PROCESS_ERROR, RESOURCE_LIMIT_ERROR, THREAD_MAX_THREADS,
    TIMEOUT_ERROR,
};

// Only these independent, Send-only thread resources may enter this leaf.
// The concrete destructor is selected by the boxed payload's vtable; normal
// (non-threaded) Object destruction has no reference to those destructors.
pub(super) struct Resource(Box<dyn std::any::Any + Send>);

pub(super) trait ResourceType: std::any::Any + Send {}
impl ResourceType for ThreadHandle {}
impl ResourceType for Channel {}
impl ResourceType for Sender {}
impl ResourceType for Receiver {}

impl Object {
    pub(super) fn thread_resource<T: ResourceType>(value: T) -> Self {
        Self::ThreadResource(Resource(Box::new(value)))
    }

    pub(super) fn thread_ref<T: ResourceType>(&self) -> Option<&T> {
        match self {
            Self::ThreadResource(value) => value.0.downcast_ref(),
            _ => None,
        }
    }

    fn thread_mut<T: ResourceType>(&mut self) -> Option<&mut T> {
        match self {
            Self::ThreadResource(value) => value.0.downcast_mut(),
            _ => None,
        }
    }
}

struct Queue {
    items: VecDeque<Arc<Graph>>,
    receiving: bool,
    senders: usize,
    receivers: usize,
}

struct Shared {
    capacity: usize,
    queue: Mutex<Queue>,
    changed: Condvar,
}

#[derive(Clone, Copy)]
enum Direction {
    Send,
    Receive,
}

struct Right {
    shared: Arc<Shared>,
    direction: Direction,
    closed: AtomicBool,
}

impl Right {
    fn new(shared: Arc<Shared>, direction: Direction) -> Self {
        Self {
            shared,
            direction,
            closed: AtomicBool::new(false),
        }
    }

    fn share(&self) -> Result<Self, i32> {
        let mut q = self.shared.queue.lock().unwrap();
        if self.closed.load(Ordering::Relaxed) {
            return Err(VALUE_ERROR);
        }
        let count = match self.direction {
            Direction::Send => &mut q.senders,
            Direction::Receive => &mut q.receivers,
        };
        *count = count.checked_add(1).ok_or(SIZE_OVERFLOW)?;
        Ok(Self::new(self.shared.clone(), self.direction))
    }

    fn close(&self) {
        let mut q = self.shared.queue.lock().unwrap();
        if self.closed.swap(true, Ordering::Relaxed) {
            return;
        }
        let count = match self.direction {
            Direction::Send => &mut q.senders,
            Direction::Receive => &mut q.receivers,
        };
        *count -= 1;
        let abandoned = if q.receivers == 0 {
            std::mem::take(&mut q.items)
        } else {
            VecDeque::new()
        };
        self.shared.changed.notify_all();
        drop(q);
        drop(abandoned);
    }
}

impl Drop for Right {
    fn drop(&mut self) {
        self.close();
    }
}

pub(super) struct Sender(Right);
pub(super) struct Receiver(Right);

impl Sender {
    pub(super) fn share(&self) -> Result<Self, i32> {
        Ok(Self(self.0.share()?))
    }
    fn send(&self, graph: Graph, timeout: Option<Duration>) -> Result<Word, i32> {
        let right = &self.0;
        let until = deadline(timeout)?;
        let mut q = right.shared.queue.lock().unwrap();
        loop {
            if right.closed.load(Ordering::Relaxed) || q.receivers == 0 {
                return Err(VALUE_ERROR);
            }
            if q.items.len() < right.shared.capacity {
                q.items.try_reserve(1).map_err(|_| SIZE_OVERFLOW)?;
                q.items.push_back(Arc::new(graph));
                right.shared.changed.notify_all();
                return Ok(0);
            }
            q = wait(&right.shared.changed, q, until)?;
        }
    }
}

impl Receiver {
    pub(super) fn share(&self) -> Result<Self, i32> {
        Ok(Self(self.0.share()?))
    }
    fn receive(&self, timeout: Option<Duration>) -> Result<Word, i32> {
        let right = &self.0;
        let until = deadline(timeout)?;
        let mut q = right.shared.queue.lock().unwrap();
        loop {
            if right.closed.load(Ordering::Relaxed) {
                return Err(VALUE_ERROR);
            }
            if !q.receiving
                && let Some(graph) = q.items.front().cloned()
            {
                // Reserve the FIFO head without consuming it. Restoration may
                // be expensive and must not hold the synchronization lock, or
                // a different sender or receiver could miss its own deadline.
                q.receiving = true;
                drop(q);
                let result = graph.decode();
                let mut q = right.shared.queue.lock().unwrap();
                q.receiving = false;
                if result.is_ok()
                    && q.items
                        .front()
                        .is_some_and(|head| Arc::ptr_eq(head, &graph))
                {
                    q.items.pop_front();
                }
                right.shared.changed.notify_all();
                drop(q);
                return result;
            }
            if q.items.is_empty() && q.senders == 0 {
                return Err(EOF_ERROR);
            }
            q = wait(&right.shared.changed, q, until)?;
        }
    }
}

pub(super) struct Channel {
    sender: Option<Sender>,
    receiver: Option<Receiver>,
}

impl Channel {
    fn new(capacity: Word) -> Result<Self, i32> {
        let capacity = usize::try_from(capacity)
            .ok()
            .filter(|v| *v > 0)
            .ok_or(VALUE_ERROR)?;
        let shared = Arc::new(Shared {
            capacity,
            queue: Mutex::new(Queue {
                items: VecDeque::new(),
                receiving: false,
                senders: 1,
                receivers: 1,
            }),
            changed: Condvar::new(),
        });
        Ok(Self {
            sender: Some(Sender(Right::new(shared.clone(), Direction::Send))),
            receiver: Some(Receiver(Right::new(shared, Direction::Receive))),
        })
    }
}

// Validate before any work. The wait deadline starts after serialization.
fn timeout(word: Option<Word>) -> Result<Option<Duration>, i32> {
    word.map(|w| {
        let seconds = f64::from_bits(w as u64);
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(VALUE_ERROR);
        }
        let duration = Duration::try_from_secs_f64(seconds).map_err(|_| VALUE_ERROR)?;
        Instant::now().checked_add(duration).ok_or(VALUE_ERROR)?;
        Ok(duration)
    })
    .transpose()
}

fn deadline(timeout: Option<Duration>) -> Result<Option<Instant>, i32> {
    timeout
        .map(|d| Instant::now().checked_add(d).ok_or(VALUE_ERROR))
        .transpose()
}

fn wait<'a, T>(
    cv: &Condvar,
    guard: MutexGuard<'a, T>,
    until: Option<Instant>,
) -> Result<MutexGuard<'a, T>, i32> {
    match until {
        None => Ok(cv.wait(guard).unwrap()),
        Some(end) => {
            let remaining = end.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(TIMEOUT_ERROR);
            }
            // Always recheck the protected predicate (including closure) with
            // the guard held; only the next call decides whether to time out.
            Ok(cv.wait_timeout(guard, remaining).unwrap().0)
        }
    }
}

enum Outcome {
    Value(Graph),
    Exception(exceptions::Exception),
    Error(i32),
}
impl Outcome {
    fn failed(&self) -> bool {
        !matches!(self, Self::Value(_))
    }
}

enum Status {
    Running,
    Finished {
        failed: bool,
        outcome: Option<Outcome>,
    },
}

struct Worker {
    state: Mutex<Status>,
    changed: Condvar,
}

pub(super) struct ThreadHandle(Arc<Worker>);
struct Registry {
    active: usize,
    jobs: Vec<Arc<Worker>>,
}
struct Global {
    registry: Mutex<Registry>,
    changed: Condvar,
}

fn global() -> &'static Global {
    static GLOBAL: OnceLock<Global> = OnceLock::new();
    GLOBAL.get_or_init(|| Global {
        registry: Mutex::new(Registry {
            active: 0,
            jobs: vec![],
        }),
        changed: Condvar::new(),
    })
}

struct Reservation {
    worker: Arc<Worker>,
    handed_off: bool,
}

impl Reservation {
    fn new() -> Result<Self, i32> {
        let mut g = global().registry.lock().unwrap();
        if g.active >= THREAD_MAX_THREADS {
            return Err(RESOURCE_LIMIT_ERROR);
        }
        let worker = Arc::new(Worker {
            state: Mutex::new(Status::Running),
            changed: Condvar::new(),
        });
        g.jobs.try_reserve(1).map_err(|_| SIZE_OVERFLOW)?;
        g.jobs.push(worker.clone());
        g.active += 1;
        Ok(Self {
            worker,
            handed_off: false,
        })
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.handed_off {
            let g = global();
            let mut registry = g.registry.lock().unwrap();
            registry.active -= 1;
            registry.jobs.retain(|job| !Arc::ptr_eq(job, &self.worker));
            g.changed.notify_all();
        }
    }
}

thread_local! {
    static RESULT: RefCell<Option<Graph>> = const {RefCell::new(None)};
}

fn publish(worker: &Arc<Worker>, outcome: Outcome) {
    let global = global();
    let mut registry = global.registry.lock().unwrap();
    let mut state = worker.state.lock().unwrap();
    let failed = outcome.failed();
    *state = Status::Finished {
        failed,
        outcome: Some(outcome),
    };
    registry.active -= 1;
    if !failed {
        registry.jobs.retain(|job| !Arc::ptr_eq(job, worker));
    }
    worker.changed.notify_all();
    global.changed.notify_all();
}

fn exception_from(status: i32, pending: Word) -> Outcome {
    let handle = unsafe { Handle::from_owned_word(pending) };
    if let Some(handle) = handle
        && let Object::Exception(e) = &*handle.borrow()
    {
        return Outcome::Exception(e.clone());
    }
    Outcome::Error(
        if status == 0 || status == EXCEPTION_SIGNAL || status == xb_abi::EXIT_SIGNAL {
            VALUE_ERROR
        } else {
            status
        },
    )
}

struct WorkerSocketFailure<'a> {
    sockets: Vec<standard::WeakSocket>,
    acknowledged: &'a AtomicBool,
}

impl WorkerSocketFailure<'_> {
    fn close(&mut self) {
        if self.acknowledged.load(Ordering::Acquire) {
            for socket in self.sockets.drain(..) {
                socket.close();
            }
        }
    }
}

impl Drop for WorkerSocketFailure<'_> {
    fn drop(&mut self) {
        // Includes an unwinding internal failure. A failed restoration or
        // OS start is not a worker failure and must not close the parent.
        self.close();
    }
}

type Wrapper = unsafe extern "C" fn(*mut Word, Word) -> i32;

fn run_worker(
    wrapper: Wrapper,
    argument: Graph,
    storage: ElementStorage,
    acknowledge: impl FnOnce() -> Result<(), i32>,
) -> Result<Outcome, i32> {
    let restored = argument.decode()?;
    drop(argument); // Drop the transport rights before invoking user code.
    let argument = restored;
    // Restored arguments own one share for the duration of the wrapper.
    let _owner = if storage.is_managed() {
        unsafe { Handle::from_owned_word(argument) }
    } else {
        None
    };
    acknowledge()?;
    let mut pending = 0;
    let status = unsafe { wrapper(&mut pending, argument) };
    let result = RESULT.with(|r| r.borrow_mut().take());
    Ok(if status == 0 && pending == 0 {
        result
            .map(Outcome::Value)
            .unwrap_or(Outcome::Error(VALUE_ERROR))
    } else {
        exception_from(status, pending)
    })
}

unsafe fn spawn(args: &[Word]) -> Result<Word, i32> {
    let reserved = Reservation::new()?;
    let storage = ElementStorage::from_word(args[1]);
    let graph = unsafe { Graph::encode(args[2], storage, true) }?;
    let function: Wrapper = unsafe { std::mem::transmute::<usize, Wrapper>(args[0] as usize) };
    spawn_graph(reserved, graph, storage, function)
}

fn spawn_graph(
    mut reserved: Reservation,
    graph: Graph,
    storage: ElementStorage,
    function: Wrapper,
) -> Result<Word, i32> {
    let worker = reserved.worker.clone();
    let environment = standard::thread_environment();
    // Start a tiny Rust-only supervisor before starting XBN work. Only the
    // supervisor joins the OS thread; user state/count queries never join or
    // wait for a foreign TLS destructor. A single shared supervisor could
    // delay unrelated workers if one TLS destructor blocked.
    let (started, response) = std::sync::mpsc::sync_channel(0);
    std::thread::Builder::new()
        .name("xbn-worker-supervisor".into())
        .stack_size(128 * 1024)
        .spawn(move || {
            let ready = Arc::new(AtomicBool::new(false));
            let worker_ready = ready.clone();
            let worker_started = started.clone();
            let os_worker =
                std::thread::Builder::new()
                    .name("xbn-worker".into())
                    .spawn(move || {
                        gc::mark_worker();
                        standard::install_thread_environment(environment);
                        let mut socket_failure = WorkerSocketFailure {
                            sockets: graph.socket_refs(),
                            acknowledged: &worker_ready,
                        };
                        let mut outcome = run_worker(function, graph, storage, || {
                            worker_started.send(Ok(())).map_err(|_| PROCESS_ERROR)?;
                            worker_ready.store(true, Ordering::Release);
                            Ok(())
                        });
                        if matches!(&outcome, Ok(value) if value.failed()) {
                            socket_failure.close();
                        }
                        // All language owners have left scope. Collect unreachable
                        // cycles and release their endpoints before OS teardown.
                        while gc::pending() {
                            if let Err(status) = gc::collect() {
                                if matches!(&outcome, Ok(value) if !value.failed()) {
                                    outcome = Ok(Outcome::Error(status));
                                }
                                break;
                            }
                        }
                        if ownership::xb_check_allocations() != 0
                            && matches!(&outcome, Ok(value) if !value.failed())
                        {
                            outcome = Ok(Outcome::Error(VALUE_ERROR));
                        }
                        if matches!(&outcome, Ok(value) if !value.failed()) {
                            socket_failure.sockets.clear();
                        }
                        outcome
                    });
            match os_worker {
                Ok(os_worker) => {
                    let outcome = os_worker.join().unwrap_or(Err(PROCESS_ERROR));
                    if ready.load(Ordering::Acquire) {
                        // The restored argument was acknowledged; the slot
                        // belongs to the supervisor through OS/TLS teardown.
                        publish(&worker, outcome.unwrap_or_else(Outcome::Error));
                    } else {
                        // Restore failed before the user wrapper ran. The OS
                        // worker is now fully joined; only the parent rolls
                        // back the reservation, and no failed job is published.
                        let _ = started.send(Err(outcome.err().unwrap_or(PROCESS_ERROR)));
                    }
                }
                Err(_) => {
                    // No XBN worker exists, so the caller releases the slot.
                    let _ = started.send(Err(PROCESS_ERROR));
                }
            }
        })
        .map_err(|_| PROCESS_ERROR)?;
    response.recv().map_err(|_| PROCESS_ERROR)??;
    reserved.handed_off = true;
    Ok(object(Object::thread_resource(ThreadHandle(
        reserved.worker.clone(),
    ))))
}

impl ThreadHandle {
    fn state(&self) -> Word {
        match &*self.0.state.lock().unwrap() {
            Status::Running => 0,
            Status::Finished { failed: false, .. } => 1,
            Status::Finished { failed: true, .. } => 2,
        }
    }

    unsafe fn join(&self, timeout: Option<Duration>, pending: *mut Word) -> Result<Word, i32> {
        let until = deadline(timeout)?;
        let mut state = self.0.state.lock().unwrap();
        loop {
            match &mut *state {
                Status::Running => state = wait(&self.0.changed, state, until)?,
                Status::Finished { outcome, .. } => {
                    let result = match outcome.as_ref().ok_or(VALUE_ERROR)? {
                        Outcome::Value(graph) => Ok(graph.decode()?),
                        Outcome::Exception(e) => {
                            let word = object(Object::Exception(e.clone()));
                            let old = unsafe { pending.replace(word) };
                            unsafe { ownership::release(old) };
                            Err(EXCEPTION_SIGNAL)
                        }
                        Outcome::Error(status) => Err(*status),
                    };
                    outcome.take();
                    drop(state);
                    global()
                        .registry
                        .lock()
                        .unwrap()
                        .jobs
                        .retain(|job| !Arc::ptr_eq(job, &self.0));
                    return result;
                }
            }
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn xb_thread_finish_main() -> i32 {
    // All main-local/module owners have already been released by generated cleanup.
    // Drain unreachable cycles before waiting for workers that may be waiting
    // for the last channel right held by such a cycle.
    while gc::pending() {
        if let Err(status) = gc::collect() {
            let mut pending = 0;
            unsafe {
                exceptions::xb_report_runtime_error(status, &mut pending);
            }
            return 1;
        }
    }
    let g = global();
    let mut registry = g.registry.lock().unwrap();
    while registry.active > 0 {
        registry = g.changed.wait(registry).unwrap();
    }
    let failed = std::mem::take(&mut registry.jobs);
    drop(registry);
    let mut result = 0;
    for worker in failed {
        let mut state = worker.state.lock().unwrap();
        if let Status::Finished { outcome, .. } = &mut *state {
            let (status, mut pending) = match outcome.take() {
                Some(Outcome::Exception(error)) => {
                    (EXCEPTION_SIGNAL, object(Object::Exception(error)))
                }
                Some(Outcome::Error(status)) => (status, 0),
                _ => continue,
            };
            unsafe {
                exceptions::xb_report_runtime_error(status, &mut pending);
            }
            result = 1;
        }
    }
    result
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_thread_op(
    operation: Word,
    args: *const Word,
    len: usize,
    result: *mut Word,
    pending: *mut Word,
) -> i32 {
    let Some(operation) = Operation::from_word(operation) else {
        return VALUE_ERROR;
    };
    let args = if len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(args, len) }
    };
    match unsafe { execute(operation, args, pending) } {
        Ok(value) => {
            unsafe { result.write(value) };
            0
        }
        Err(status) => status,
    }
}

unsafe fn execute(op: Operation, args: &[Word], pending: *mut Word) -> Result<Word, i32> {
    match op {
        Operation::ThreadSpawn => unsafe { spawn(args) },
        Operation::ThreadComplete => {
            let graph =
                unsafe { Graph::encode(args[1], ElementStorage::from_word(args[0]), false) }?;
            RESULT.with(|r| *r.borrow_mut() = Some(graph));
            Ok(0)
        }
        Operation::ThreadCount => Ok(global().registry.lock().unwrap().active as Word),
        Operation::ThreadChannel => Ok(object(Object::thread_resource(Channel::new(args[0])?))),
        Operation::ThreadTakeSender | Operation::ThreadTakeReceiver => {
            let mut channel = unsafe { object_at(&args[0]) }.borrow_mut();
            let Some(channel) = channel.thread_mut::<Channel>() else {
                return Err(VALUE_ERROR);
            };
            match op {
                Operation::ThreadTakeSender => Ok(object(Object::thread_resource(
                    channel.sender.take().ok_or(VALUE_ERROR)?,
                ))),
                _ => Ok(object(Object::thread_resource(
                    channel.receiver.take().ok_or(VALUE_ERROR)?,
                ))),
            }
        }
        Operation::ThreadSend => {
            let timeout = timeout(args.get(3).copied())?;
            let graph =
                unsafe { Graph::encode(args[2], ElementStorage::from_word(args[1]), false) }?;
            let receiver = unsafe { object_at(&args[0]) }.borrow();
            let Some(sender) = receiver.thread_ref::<Sender>() else {
                return Err(VALUE_ERROR);
            };
            sender.send(graph, timeout)
        }
        Operation::ThreadReceive => {
            let timeout = timeout(args.get(1).copied())?;
            let receiver = unsafe { object_at(&args[0]) }.borrow();
            let Some(receiver) = receiver.thread_ref::<Receiver>() else {
                return Err(VALUE_ERROR);
            };
            receiver.receive(timeout)
        }
        Operation::ThreadClose => {
            let endpoint = unsafe { object_at(&args[0]) }.borrow();
            if let Some(sender) = endpoint.thread_ref::<Sender>() {
                sender.0.close();
            } else if let Some(receiver) = endpoint.thread_ref::<Receiver>() {
                receiver.0.close();
            } else {
                return Err(VALUE_ERROR);
            }
            Ok(0)
        }
        Operation::ThreadJoin => {
            let timeout = timeout(args.get(1).copied())?;
            let receiver = unsafe { object_at(&args[0]) }.borrow();
            let Some(handle) = receiver.thread_ref::<ThreadHandle>() else {
                return Err(VALUE_ERROR);
            };
            unsafe { handle.join(timeout, pending) }
        }
        Operation::ThreadState => {
            let receiver = unsafe { object_at(&args[0]) }.borrow();
            let Some(handle) = receiver.thread_ref::<ThreadHandle>() else {
                return Err(VALUE_ERROR);
            };
            Ok(handle.state())
        }
        _ => Err(VALUE_ERROR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resource_downcasts_and_drop_stay_type_checked() {
        use std::mem::{align_of, size_of};
        eprintln!(
            "Object size/align: {}/{}; Allocation size/align: {}/{}",
            size_of::<Object>(),
            align_of::<Object>(),
            size_of::<ownership::Allocation>(),
            align_of::<ownership::Allocation>()
        );

        let channel = Object::thread_resource(Channel::new(1).unwrap());
        assert!(!channel.gc_candidate());
        assert!(channel.gc_slot(0).is_none());
        assert!(channel.thread_ref::<Channel>().is_some());
        assert!(channel.thread_ref::<ThreadHandle>().is_none());
        assert!(channel.thread_ref::<Receiver>().is_none());
        assert!(Object::Exit(0).thread_ref::<Channel>().is_none());

        let handle = Handle::new(channel);
        let word = handle.borrowed_word();
        let mut pending = 0;
        for op in [
            Operation::ThreadClose,
            Operation::ThreadState,
            Operation::ThreadJoin,
            Operation::ThreadReceive,
        ] {
            assert_eq!(
                unsafe { execute(op, &[word], &mut pending) },
                Err(VALUE_ERROR)
            );
        }
        assert_eq!(pending, 0);
        let sender =
            unsafe { execute(Operation::ThreadTakeSender, &[word], &mut pending) }.unwrap();
        let sender = unsafe { Handle::from_owned_word(sender) }.unwrap();
        assert_eq!(
            unsafe {
                execute(
                    Operation::ThreadTakeReceiver,
                    &[sender.borrowed_word()],
                    &mut pending,
                )
            },
            Err(VALUE_ERROR)
        );
        let receiver =
            unsafe { execute(Operation::ThreadTakeReceiver, &[word], &mut pending) }.unwrap();
        let receiver = unsafe { Handle::from_owned_word(receiver) }.unwrap();
        drop(sender);
        // Dynamic destruction must close the last sender right.
        assert_eq!(
            unsafe {
                execute(
                    Operation::ThreadReceive,
                    &[receiver.borrowed_word()],
                    &mut pending,
                )
            },
            Err(EOF_ERROR)
        );
    }

    fn graph(n: Word) -> Graph {
        unsafe { Graph::encode(n, StorageKind::Immediate.element(), false) }.unwrap()
    }

    #[test]
    fn fifo_and_timeout_and_last_owners() {
        let mut ch = Channel::new(2).ok().unwrap();
        let tx = ch.sender.take().unwrap();
        let rx = ch.receiver.take().unwrap();
        let tx2 = tx.share().ok().unwrap();
        tx.send(graph(1), None).unwrap();
        tx2.send(graph(2), None).unwrap();
        assert_eq!(tx.send(graph(3), Some(Duration::ZERO)), Err(TIMEOUT_ERROR));
        tx.0.close();
        assert_eq!(rx.receive(None), Ok(1));
        drop(tx2);
        assert_eq!(rx.receive(None), Ok(2));
        assert_eq!(rx.receive(None), Err(EOF_ERROR));
        assert_eq!(rx.receive(None), Err(EOF_ERROR));
        assert_eq!(tx.send(graph(3), None), Err(VALUE_ERROR));
    }

    #[test]
    fn last_receiver_wakes_blocked_send() {
        let mut ch = Channel::new(1).ok().unwrap();
        let tx = ch.sender.take().unwrap();
        let rx = ch.receiver.take().unwrap();
        tx.send(graph(1), None).unwrap();
        let worker = std::thread::spawn(move || tx.send(graph(2), Some(Duration::from_secs(2))));
        drop(rx);
        assert_eq!(worker.join().unwrap(), Err(VALUE_ERROR));
    }

    #[test]
    fn unused_permissions_are_released() {
        let mut ch = Channel::new(1).ok().unwrap();
        let tx = ch.sender.take().unwrap();
        drop(ch);
        assert_eq!(tx.send(graph(1), None), Err(VALUE_ERROR));
    }

    #[test]
    fn validate_timeout() {
        for seconds in [-1.0, f64::INFINITY, f64::NAN, f64::MAX] {
            assert_eq!(timeout(Some(seconds.to_bits() as Word)), Err(VALUE_ERROR));
        }
        assert_eq!(timeout(Some(0)), Ok(Some(Duration::ZERO)));
        assert_eq!(timeout(None), Ok(None));
    }

    // All worker-registry assertions are in one test because the registry is
    // process-wide, just as it is for compiled programs.
    #[test]
    fn reservations_state_timeout_and_one_join() {
        let mut slots = vec![];
        for _ in 0..THREAD_MAX_THREADS {
            slots.push(Reservation::new().ok().unwrap());
        }
        assert!(matches!(Reservation::new(), Err(RESOURCE_LIMIT_ERROR)));
        assert_eq!(global().registry.lock().unwrap().active, THREAD_MAX_THREADS);
        drop(slots);
        assert_eq!(global().registry.lock().unwrap().active, 0);

        // The argument transport can fail while restoring a partial cycle.
        // The caller must receive the error, not a failed join handle, and
        // the reservation must be gone after worker GC/OS teardown.
        static RAN: AtomicBool = AtomicBool::new(false);
        unsafe extern "C" fn must_not_run(_: *mut Word, _: Word) -> i32 {
            RAN.store(true, Ordering::Release);
            VALUE_ERROR
        }
        assert_eq!(
            spawn_graph(
                Reservation::new().unwrap(),
                Graph::malformed_for_test(),
                ElementStorage::from_word(1),
                must_not_run,
            ),
            Err(VALUE_ERROR)
        );
        assert!(!RAN.load(Ordering::Acquire));
        assert_eq!(global().registry.lock().unwrap().active, 0);
        assert!(global().registry.lock().unwrap().jobs.is_empty());
        assert_eq!(xb_thread_finish_main(), 0);

        static RELEASE: AtomicBool = AtomicBool::new(false);
        unsafe extern "C" fn worker(_: *mut Word, value: Word) -> i32 {
            while !RELEASE.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            RESULT.with(|r| *r.borrow_mut() = Some(graph(value + 1)));
            0
        }
        let lhs = unsafe { spawn(&[worker as *const () as Word, 0, 41]) }.unwrap();
        let h = unsafe { Handle::from_owned_word(lhs) }.unwrap();
        let state = h.borrow();
        let Some(handle) = state.thread_ref::<ThreadHandle>() else {
            panic!()
        };
        let mut pending = 0;
        assert_eq!(
            unsafe { handle.join(Some(Duration::ZERO), &mut pending) },
            Err(TIMEOUT_ERROR)
        );
        RELEASE.store(true, Ordering::Release);
        assert_eq!(
            unsafe { handle.join(Some(Duration::from_secs(2)), &mut pending) },
            Ok(42)
        );
        assert_eq!(handle.state(), 1);
        assert_eq!(unsafe { handle.join(None, &mut pending) }, Err(VALUE_ERROR));
        assert_eq!(global().registry.lock().unwrap().active, 0);
        assert_eq!(xb_thread_finish_main(), 0);

        // Real workers block without consuming CPU until every slot is live.
        static BARRIER: OnceLock<std::sync::Barrier> = OnceLock::new();
        unsafe extern "C" fn blocked(_: *mut Word, value: Word) -> i32 {
            BARRIER.get().unwrap().wait();
            RESULT.with(|r| *r.borrow_mut() = Some(graph(value)));
            0
        }
        BARRIER
            .set(std::sync::Barrier::new(THREAD_MAX_THREADS + 1))
            .unwrap();
        let mut workers = vec![];
        for i in 0..THREAD_MAX_THREADS {
            let word = unsafe { spawn(&[blocked as *const () as Word, 0, i as Word]) }.unwrap();
            workers.push(unsafe { Handle::from_owned_word(word) }.unwrap());
        }
        assert_eq!(global().registry.lock().unwrap().active, THREAD_MAX_THREADS);
        assert_eq!(
            unsafe { spawn(&[blocked as *const () as Word, 0, 0]) },
            Err(RESOURCE_LIMIT_ERROR)
        );
        BARRIER.get().unwrap().wait();
        let deadline = Instant::now() + Duration::from_secs(5);
        while global().registry.lock().unwrap().active != 0 {
            assert!(Instant::now() < deadline, "worker completion timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
        // Start another worker before joining any of the completed handles.
        let next = unsafe { spawn(&[worker as *const () as Word, 0, 7]) }.unwrap();
        let next = unsafe { Handle::from_owned_word(next) }.unwrap();
        if let Some(handle) = next.borrow().thread_ref::<ThreadHandle>() {
            assert_eq!(unsafe { handle.join(None, &mut pending) }, Ok(8));
        }
        for (i, h) in workers.iter().enumerate() {
            let b = h.borrow();
            let Some(handle) = b.thread_ref::<ThreadHandle>() else {
                panic!()
            };
            assert_eq!(handle.state(), 1);
            assert_eq!(unsafe { handle.join(None, &mut pending) }, Ok(i as Word));
        }
        unsafe extern "C" fn failing(pending: *mut Word, _: Word) -> i32 {
            unsafe {
                pending.write(exceptions::exception_value(
                    xb_abi::ExceptionKind::ValueError,
                    "worker failure".to_owned(),
                ))
            };
            EXCEPTION_SIGNAL
        }
        let failed = unsafe { spawn(&[failing as *const () as Word, 0, 0]) }.unwrap();
        let failed = unsafe { Handle::from_owned_word(failed) }.unwrap();
        if let Some(handle) = failed.borrow().thread_ref::<ThreadHandle>() {
            assert_eq!(
                unsafe { handle.join(None, &mut pending) },
                Err(EXCEPTION_SIGNAL)
            );
            assert_eq!(handle.state(), 2);
            assert_eq!(
                unsafe { exceptions::xb_pending_kind(&pending) },
                xb_abi::ExceptionKind::ValueError as Word
            );
            unsafe { ownership::release(std::mem::take(&mut pending)) };
            assert_eq!(unsafe { handle.join(None, &mut pending) }, Err(VALUE_ERROR));
        }
        let dropped = unsafe { spawn(&[failing as *const () as Word, 0, 0]) }.unwrap();
        unsafe { ownership::release(dropped) };
        assert_eq!(xb_thread_finish_main(), 1);
        assert_eq!(xb_thread_finish_main(), 0);

        // An external library may run native TLS destruction after the
        // generated wrapper returns. Delay it deterministically and verify
        // that neither the slot nor Completed is published prematurely.
        static TLS_ENTERED: AtomicBool = AtomicBool::new(false);
        static TLS_RELEASE: AtomicBool = AtomicBool::new(false);
        struct DelayedTls;
        impl Drop for DelayedTls {
            fn drop(&mut self) {
                TLS_ENTERED.store(true, Ordering::Release);
                while !TLS_RELEASE.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
            }
        }
        thread_local! { static DELAYED_TLS: DelayedTls = const {DelayedTls}; }
        unsafe extern "C" fn tls_worker(_: *mut Word, value: Word) -> i32 {
            DELAYED_TLS.with(|_| {});
            RESULT.with(|r| *r.borrow_mut() = Some(graph(value)));
            0
        }
        let word = unsafe { spawn(&[tls_worker as *const () as Word, 0, 19]) }.unwrap();
        let tls = unsafe { Handle::from_owned_word(word) }.unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while !TLS_ENTERED.load(Ordering::Acquire) {
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
        let tls_ref = tls.borrow();
        let Some(tls_handle) = tls_ref.thread_ref::<ThreadHandle>() else {
            panic!()
        };
        assert_eq!(tls_handle.state(), 0);
        assert_eq!(global().registry.lock().unwrap().active, 1);
        assert_eq!(
            unsafe { tls_handle.join(Some(Duration::ZERO), &mut pending) },
            Err(TIMEOUT_ERROR)
        );
        let other = unsafe { spawn(&[worker as *const () as Word, 0, 2]) }.unwrap();
        let other = unsafe { Handle::from_owned_word(other) }.unwrap();
        if let Some(handle) = other.borrow().thread_ref::<ThreadHandle>() {
            assert_eq!(
                unsafe { handle.join(Some(Duration::from_secs(2)), &mut pending) },
                Ok(3)
            );
        }
        assert_eq!(tls_handle.state(), 0);
        TLS_RELEASE.store(true, Ordering::Release);
        assert_eq!(
            unsafe { tls_handle.join(Some(Duration::from_secs(2)), &mut pending) },
            Ok(19)
        );
        assert_eq!(tls_handle.state(), 1);
        assert_eq!(global().registry.lock().unwrap().active, 0);
    }

    #[test]
    fn endpoints_have_independent_rights_and_wire_aliases() {
        let mut ch = Channel::new(1).ok().unwrap();
        let sender = Handle::new(Object::thread_resource(ch.sender.take().unwrap()));
        let record = Handle::new(Object::Record(vec![
            Value::Ref(sender.clone()),
            Value::Ref(sender.clone()),
        ]));
        let transfer =
            unsafe { Graph::encode(record.borrowed_word(), StorageKind::Record.element(), true) }
                .unwrap();
        assert!(matches!(
            unsafe { Graph::encode(record.borrowed_word(), StorageKind::Record.element(), false) },
            Err(VALUE_ERROR)
        ));
        let copy = transfer.decode().unwrap();
        drop(transfer);
        let copy = unsafe { Handle::from_owned_word(copy) }.unwrap();
        let r = copy.borrow();
        let Object::Record(fields) = &*r else {
            panic!()
        };
        assert_eq!(fields[0].borrowed_word(), fields[1].borrowed_word());
        assert_ne!(fields[0].borrowed_word(), sender.borrowed_word());
        let endpoint = fields[0].owned_handle().unwrap().borrow();
        let Some(other) = endpoint.thread_ref::<Sender>() else {
            panic!()
        };
        let original = sender.borrow();
        let Some(original) = original.thread_ref::<Sender>() else {
            panic!()
        };
        original.0.close();
        assert_eq!(other.send(graph(9), None), Ok(0));
        other.0.close();
        let rx = ch.receiver.take().unwrap();
        assert_eq!(rx.receive(None), Ok(9));
        assert_eq!(rx.receive(None), Err(EOF_ERROR));
        assert!(matches!(original.share(), Err(VALUE_ERROR)));
    }

    #[test]
    fn failed_restore_preserves_parent_sockets_and_acknowledged_failure_closes_them() {
        use std::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (socket, _) = listener.accept().unwrap();
        let parent = standard::TcpConnection::new(socket).unwrap();
        let udp = standard::UdpEndpoint::new(std::net::UdpSocket::bind(("127.0.0.1", 0)).unwrap()).unwrap();
        let listener = standard::TcpListenerResource::new(listener).unwrap();
        let shared = parent.clone();
        let shared_udp = udp.clone();
        let shared_listener = listener.clone();
        std::thread::spawn(move || {
            gc::mark_worker();
            let graph = Graph::malformed_with_sockets_for_test(shared, shared_udp, shared_listener);
            let acknowledged = AtomicBool::new(false);
            let failure = WorkerSocketFailure {
                sockets: graph.socket_refs(),
                acknowledged: &acknowledged,
            };
            assert_eq!(graph.decode(), Err(VALUE_ERROR));
            drop(graph);
            drop(failure);
            while gc::pending() {
                gc::collect().unwrap();
            }
            assert_eq!(ownership::xb_check_allocations(), 0);
        }).join().unwrap();
        assert!(!parent.closed());
        assert!(!udp.closed());
        assert!(!listener.closed());
        // Once start has been acknowledged, an unsuccessful worker has to
        // stop the same shared connection, rather than leaving peers waiting.
        let acknowledged = AtomicBool::new(true);
        drop(WorkerSocketFailure {
            sockets: vec![parent.downgrade(), udp.downgrade(), listener.downgrade()],
            acknowledged: &acknowledged,
        });
        assert!(parent.closed());
        assert!(udp.closed());
        assert!(listener.closed());
        drop(peer);
    }

    #[test]
    fn receive_failure_does_not_consume_message() {
        std::thread::spawn(|| {
            gc::mark_worker();
            let mut ch = Channel::new(1).ok().unwrap();
            let tx = ch.sender.take().unwrap();
            let rx = ch.receiver.take().unwrap();
            tx.send(Graph::malformed_for_test(), None).unwrap();
            for _ in 0..2 {
                assert_eq!(rx.receive(Some(Duration::ZERO)), Err(VALUE_ERROR));
                assert_eq!(rx.0.shared.queue.lock().unwrap().items.len(), 1);
            }
            rx.0.close();
            assert!(rx.0.shared.queue.lock().unwrap().items.is_empty());
            while gc::pending() {
                gc::collect().unwrap();
            }
            assert_eq!(ownership::xb_check_allocations(), 0);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn failed_spawn_encoding_releases_endpoint_rights() {
        let mut ch = Channel::new(1).ok().unwrap();
        let sender = Handle::new(Object::thread_resource(ch.sender.take().unwrap()));
        let forbidden = Handle::new(Object::thread_resource(Channel::new(1).ok().unwrap()));
        let record = Handle::new(Object::Record(vec![
            Value::Ref(sender.clone()),
            Value::Ref(forbidden),
        ]));
        assert!(matches!(
            unsafe { Graph::encode(record.borrowed_word(), StorageKind::Record.element(), true) },
            Err(VALUE_ERROR)
        ));
        let s = sender.borrow();
        let Some(s) = s.thread_ref::<Sender>() else {
            panic!()
        };
        s.0.close();
        let rx = ch.receiver.take().unwrap();
        assert_eq!(rx.receive(Some(Duration::ZERO)), Err(EOF_ERROR));
    }

    #[test]
    fn notifications_do_not_extend_the_wait_deadline() {
        let mut ch = Channel::new(1).ok().unwrap();
        let tx = ch.sender.take().unwrap();
        let rx = ch.receiver.take().unwrap();
        tx.send(graph(1), None).unwrap();
        let shared = tx.0.shared.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let pulser = std::thread::spawn(move || {
            while !signal.load(Ordering::Acquire) {
                shared.changed.notify_all();
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let limit = Duration::from_millis(20);
        let now = Instant::now();
        let result = tx.send(graph(2), Some(limit));
        stop.store(true, Ordering::Release);
        pulser.join().unwrap();
        assert_eq!(result, Err(TIMEOUT_ERROR));
        assert!(now.elapsed() >= limit);
        assert_eq!(rx.receive(Some(Duration::ZERO)), Ok(1));
        assert_eq!(rx.receive(Some(Duration::ZERO)), Err(TIMEOUT_ERROR));
    }

    #[test]
    fn reserved_fifo_head_is_not_consumed_by_other_receivers() {
        let mut ch = Channel::new(1).ok().unwrap();
        let tx = ch.sender.take().unwrap();
        let rx = ch.receiver.take().unwrap();
        let second = rx.share().ok().unwrap();
        tx.send(graph(11), None).unwrap();
        {
            let mut q = rx.0.shared.queue.lock().unwrap();
            q.receiving = true; // Represents ongoing restoration outside the lock.
        }
        assert_eq!(tx.send(graph(12), Some(Duration::ZERO)), Err(TIMEOUT_ERROR));
        drop(tx);
        // A reserved message remains queued, even after the last sender closes.
        assert_eq!(second.receive(Some(Duration::ZERO)), Err(TIMEOUT_ERROR));
        rx.0.shared.queue.lock().unwrap().receiving = false;
        assert_eq!(second.receive(Some(Duration::ZERO)), Ok(11));
        assert_eq!(second.receive(Some(Duration::ZERO)), Err(EOF_ERROR));
    }
}
