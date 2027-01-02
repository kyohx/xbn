//! A trial stays local to a candidate. Work lists contain stable, individually
//! allocated links: a slice never resizes a graph-wide table or drops a whole list.
use super::{
    Word,
    ownership::{Allocation, observe},
};
use std::{
    alloc::{Layout, alloc},
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::{Rc, Weak},
    sync::atomic::{AtomicUsize, Ordering},
};

const BUDGET: usize = 256;
const INTERVAL: usize = 64;

// Test binaries can force phase boundaries. Normal builds never read
// environment variables or introduce options into the language API.
#[cfg(feature = "track-allocations")]
thread_local! {
    static LIMITS: (usize,usize) = {
        let read = |name| std::env::var(name).ok().and_then(|s|s.parse().ok());
        (read("XBN_GC_WORK_BUDGET").filter(|&n|n>0).unwrap_or(BUDGET),
         read("XBN_GC_INTERVAL").unwrap_or(INTERVAL))
    };
}
#[inline]
fn limits() -> (usize, usize) {
    #[cfg(feature = "track-allocations")]
    {
        LIMITS.with(|&limits| limits)
    }
    #[cfg(not(feature = "track-allocations"))]
    {
        (BUDGET, INTERVAL)
    }
}

#[unsafe(no_mangle)]
pub static xb_gc_has_work: AtomicUsize = AtomicUsize::new(0);

struct Wake(Cell<bool>, Cell<bool>);
impl Wake {
    fn set(&self, value: bool) {
        if self.0.replace(value) != value && !self.1.get() {
            if value {
                xb_gc_has_work.fetch_add(1, Ordering::Release);
            } else {
                xb_gc_has_work.fetch_sub(1, Ordering::Release);
            }
        }
    }
}
impl Drop for Wake {
    fn drop(&mut self) {
        self.set(false);
    }
}

thread_local! {
    static WAKE: Wake = const { Wake(Cell::new(false), Cell::new(false)) };
    static QUEUE: RefCell<Queue> = const { RefCell::new(Queue::new()) };
    static STATE: RefCell<State> = const { RefCell::new(State::new()) };
    static INVALID: Cell<bool> = const { Cell::new(false) };
    static COUNTDOWN: Cell<usize> = Cell::new(limits().1);
}

#[derive(Default, Clone, Copy)]
#[cfg(any(feature = "gc-metrics", test))]
struct Metrics {
    registered: usize,
    duplicate: usize,
    stale: usize,
    popped: usize,
    nodes: usize,
    slots: usize,
    slices: usize,
    work: usize,
    max_work: usize,
    #[cfg(feature = "gc-metrics")]
    max_pause_ns: u128,
    finalized: usize,
}
#[cfg(any(feature = "gc-metrics", test))]
thread_local! { static METRICS: Cell<Metrics> = Cell::default(); }
macro_rules! metric {
    ($m:ident,$s:expr) => {
        #[cfg(any(feature = "gc-metrics", test))]
        {
            let _ = METRICS.try_with(|record| {
                let mut $m = record.get();
                $s;
                record.set($m);
            });
        }
    };
}

/// One queue ticket per cycle-capable allocation. Its weak owner and link are
/// populated only while queued. Mutator drops need no fallible scratch space.
pub(super) struct Ticket {
    weak: Weak<Allocation>,
    next: Option<NonNull<Ticket>>,
}
impl Ticket {
    pub(super) fn new() -> Box<Self> {
        Box::new(Self {
            weak: Weak::new(),
            next: None,
        })
    }
}

struct Queue {
    head: Option<NonNull<Ticket>>,
    tail: Option<NonNull<Ticket>>,
}
impl Queue {
    const fn new() -> Self {
        Self {
            head: None,
            tail: None,
        }
    }
    fn push(&mut self, ticket: Box<Ticket>) {
        let ptr = Some(NonNull::from(Box::leak(ticket)));
        if let Some(mut tail) = self.tail {
            // The queue owns every linked ticket and no reference escapes.
            unsafe { tail.as_mut().next = ptr };
        } else {
            self.head = ptr;
        }
        self.tail = ptr;
    }
    fn pop(&mut self) -> Option<Box<Ticket>> {
        let mut ticket = unsafe { Box::from_raw(self.head?.as_ptr()) };
        self.head = ticket.next.take();
        if self.head.is_none() {
            self.tail = None;
        }
        Some(ticket)
    }
}
impl Drop for Queue {
    fn drop(&mut self) {
        while self.pop().is_some() {}
    }
}

pub(super) fn changed() {
    // Changes are relevant only while a precommit trial observes this node.
    // Release/cleanup phases do not use the invalid bit.
    INVALID.set(true);
}

pub(super) fn candidate(allocation: &Rc<Allocation>) {
    if !allocation.tracked {
        return;
    }
    let Some(mut ticket) = allocation.ticket.take() else {
        metric!(m, m.duplicate += 1);
        return;
    };
    // Runtime objects may outlive TLS during host thread shutdown.
    ticket.weak = Rc::downgrade(allocation);
    if QUEUE.try_with(|q| q.borrow_mut().push(ticket)).is_ok() {
        let _ = WAKE.try_with(|wake| wake.set(true));
        metric!(m, m.registered += 1);
    }
}

fn pop_candidate() -> Option<Rc<Allocation>> {
    let mut ticket = QUEUE.with_borrow_mut(Queue::pop)?;
    metric!(m, m.popped += 1);
    let weak = std::mem::take(&mut ticket.weak);
    if let Some(rc) = weak.upgrade() {
        rc.ticket.set(Some(ticket));
        Some(rc)
    } else {
        metric!(m, m.stale += 1);
        None
    }
}

/// A worker never changes the legacy main-only global wake flag. This
/// preserves the ordinary single-threaded and old library fast path.
pub(super) fn mark_worker() {
    WAKE.with(|wake| {
        assert!(!wake.0.get());
        wake.1.set(true);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn xb_gc_local_pending() -> usize {
    usize::from(pending())
}

pub(super) fn pending() -> bool {
    WAKE.with(|wake| wake.0.get())
}

// gc_slot returns either zero or a borrowed, live, owned child pointer.
fn is_tracked(child: Word) -> bool {
    child != 0 && unsafe { &*(child as *const Allocation) }.tracked
}

type Link = Option<NonNull<Entry>>;
/// Stable scratch record. There is exactly one protection (the raw Rc word)
/// per enrolled node; owned strong counts exclude it.
pub(super) struct Entry {
    word: Word,
    incoming: usize,
    live: bool,
    next: Link,
    mark_next: Link,
}

// Reserve exactly one record at a time. Failure is observable and no table
// relocations are hidden in a single unit of collector work.
fn entry(value: Entry) -> Result<NonNull<Entry>, i32> {
    #[cfg(test)]
    if FAIL.with(|count| count.get() == Some(0)) {
        FAIL.set(None);
        return Err(xb_abi::SIZE_OVERFLOW);
    } else {
        FAIL.with(|count| count.set(count.get().map(|n| n - 1)));
    }
    let ptr = NonNull::new(unsafe { alloc(Layout::new::<Entry>()) }.cast::<Entry>())
        .ok_or(xb_abi::SIZE_OVERFLOW)?;
    unsafe { ptr.as_ptr().write(value) };
    Ok(ptr)
}
#[cfg(test)]
thread_local! { static FAIL: Cell<Option<usize>> = const { Cell::new(None) }; }

#[derive(PartialEq, Eq, Copy, Clone)]
enum Phase {
    Idle,
    Discover,
    Roots,
    Propagate,
    Prepare,
    Drain,
    Cleanup,
    Retry,
}

struct State {
    phase: Phase,
    first: Link,
    last: Link,
    current: Link,
    slot: usize,
    visit: bool,
    marked_head: Link,
    marked_tail: Link,
    restart: Weak<Allocation>,
    deferred: Word,
}

impl State {
    const fn new() -> Self {
        Self {
            phase: Phase::Idle,
            first: None,
            last: None,
            current: None,
            slot: 0,
            visit: true,
            marked_head: None,
            marked_tail: None,
            restart: Weak::new(),
            deferred: 0,
        }
    }
    fn enroll(&mut self, word: Word) -> Result<NonNull<Entry>, i32> {
        let rc = unsafe { observe(word) };
        if let Some(ptr) = rc.trial.get() {
            return Ok(ptr);
        }
        let new = entry(Entry {
            word,
            incoming: 0,
            live: false,
            next: None,
            mark_next: None,
        })?;
        // The world runs only outside a slice and every raw entry is protected.
        unsafe { Rc::increment_strong_count(word as *const Allocation) };
        rc.trial.set(Some(new));
        if let Some(mut last) = self.last {
            unsafe {
                last.as_mut().next = Some(new);
            }
        } else {
            self.first = Some(new);
        }
        self.last = Some(new);
        Ok(new)
    }
    fn rewind(&mut self, phase: Phase) {
        self.phase = phase;
        self.current = self.first;
        self.slot = 0;
        self.visit = true;
    }
    fn next(&mut self, ptr: NonNull<Entry>) {
        self.current = unsafe { ptr.as_ref().next };
        self.slot = 0;
        self.visit = true;
    }
    fn mark(&mut self, mut ptr: NonNull<Entry>) {
        let e = unsafe { ptr.as_mut() };
        if e.live {
            return;
        }
        e.live = true;
        if let Some(mut tail) = self.marked_tail {
            unsafe { tail.as_mut().mark_next = Some(ptr) };
        } else {
            self.marked_head = Some(ptr);
        }
        self.marked_tail = Some(ptr);
    }
    // A last collector-owned share never recursively destroys its payload.
    // It becomes an intrusive pending drop; no new allocation is required.
    fn relinquish(&mut self, word: Word, language_edge: bool) {
        if word == 0 {
            return;
        }
        let rc = unsafe { observe(word) };
        if Rc::strong_count(&rc) == 1 {
            rc.next_drop.set(self.deferred);
            self.deferred = word;
            return;
        }
        if language_edge
            && rc.tracked
            && rc.trial.get().is_none_or(|p| unsafe { p.as_ref().live })
            && Rc::strong_count(&rc) > 1 + usize::from(rc.trial.get().is_some())
        {
            candidate(&rc);
        }
        unsafe { Rc::decrement_strong_count(word as *const Allocation) };
    }

    // Caller counts one unit, even when a stale entry or phase transition
    // makes no visible progress. No operation loops through an object here.
    fn unit(&mut self) -> Result<usize, i32> {
        if self.deferred != 0 {
            let word = self.deferred;
            let rc = unsafe { observe(word) };
            let item = rc.value.borrow_mut().gc_pop();
            if let Some(child) = item {
                self.relinquish(child, true);
                return Ok(0);
            }
            self.deferred = rc.next_drop.replace(0);
            let tracked = usize::from(rc.tracked);
            unsafe { Rc::decrement_strong_count(word as *const Allocation) };
            return Ok(tracked);
        }

        if matches!(
            self.phase,
            Phase::Discover | Phase::Roots | Phase::Propagate | Phase::Prepare
        ) && INVALID.replace(false)
        {
            self.phase = Phase::Retry;
        }
        match self.phase {
            Phase::Idle => {
                if let Some(rc) = pop_candidate() {
                    INVALID.set(false);
                    self.restart = Rc::downgrade(&rc);
                    if let Err(err) = self.enroll(Rc::as_ptr(&rc) as Word) {
                        candidate(&rc);
                        self.restart = Weak::new();
                        return Err(err);
                    }
                    self.rewind(Phase::Discover);
                }
            }
            Phase::Discover => {
                let Some(ptr) = self.current else {
                    self.rewind(Phase::Roots);
                    return Ok(0);
                };
                if self.visit {
                    self.visit = false;
                    metric!(m, m.nodes += 1);
                    return Ok(0);
                }
                let word = unsafe { ptr.as_ref().word };
                let rc = unsafe { observe(word) };
                let edge = rc.value.borrow().gc_slot(self.slot);
                if let Some(child) = edge {
                    self.slot += 1;
                    metric!(m, m.slots += 1);
                    // A known leaf cannot lead back into the cycle. Its
                    // parent slot is charged, but aliasing the leaf must not
                    // invalidate the trial (nor require a scratch entry).
                    if is_tracked(child) {
                        match self.enroll(child) {
                            Ok(mut dest) => unsafe { dest.as_mut().incoming += 1 },
                            Err(err) => {
                                self.phase = Phase::Retry;
                                return Err(err);
                            }
                        }
                    }
                } else {
                    self.next(ptr);
                }
            }
            Phase::Roots => {
                let Some(ptr) = self.current else {
                    self.phase = Phase::Propagate;
                    self.slot = 0;
                    self.visit = true;
                    return Ok(0);
                };
                let e = unsafe { ptr.as_ref() };
                let count = Rc::strong_count(&*unsafe { observe(e.word) });
                if count > e.incoming + 1 {
                    self.mark(ptr);
                }
                self.next(ptr);
            }
            Phase::Propagate => {
                let Some(ptr) = self.marked_head else {
                    self.rewind(Phase::Prepare);
                    return Ok(0);
                };
                if self.visit {
                    self.visit = false;
                    return Ok(0);
                }
                let rc = unsafe { observe(ptr.as_ref().word) };
                let edge = rc.value.borrow().gc_slot(self.slot);
                if let Some(child) = edge {
                    self.slot += 1;
                    metric!(m, m.slots += 1);
                    if is_tracked(child) {
                        let dest = unsafe { &*(child as *const Allocation) }
                            .trial
                            .get()
                            .expect("a scanned owned edge was enrolled");
                        self.mark(dest);
                    }
                } else {
                    self.marked_head = unsafe { ptr.as_ref().mark_next };
                    if self.marked_head.is_none() {
                        self.marked_tail = None;
                    }
                    self.slot = 0;
                    self.visit = true;
                }
            }
            Phase::Prepare => {
                // All dead nodes already have protection records, and all
                // objects have an intrusive pending-drop slot. Nothing in
                // destruction can grow a scratch table after this transition.
                // No whole-graph action is needed to publish the group.
                self.rewind(Phase::Drain);
                self.restart = Weak::new();
            }
            Phase::Drain => {
                let Some(ptr) = self.current else {
                    self.phase = Phase::Cleanup;
                    return Ok(0);
                };
                let e = unsafe { ptr.as_ref() };
                if !e.live {
                    let rc = unsafe { observe(e.word) };
                    let item = rc.value.borrow_mut().gc_pop();
                    if let Some(child) = item {
                        self.relinquish(child, true);
                        return Ok(0);
                    }
                }
                self.next(ptr);
            }
            Phase::Cleanup | Phase::Retry => {
                if let Some(ptr) = self.first {
                    // Entries can be destroyed one at a time once traversal
                    // has stopped. No remaining operation dereferences their
                    // former mark-list links or lookup pointers.
                    let e = unsafe { Box::from_raw(ptr.as_ptr()) };
                    self.first = e.next;
                    if self.first.is_none() {
                        self.last = None;
                    }
                    unsafe { &*(e.word as *const Allocation) }.trial.set(None);
                    self.relinquish(e.word, false);
                } else {
                    if self.phase == Phase::Retry
                        && let Some(rc) = self.restart.upgrade()
                    {
                        candidate(&rc);
                    }
                    self.restart = Weak::new();
                    self.phase = Phase::Idle;
                    self.current = None;
                    self.marked_head = None;
                    self.marked_tail = None;
                }
            }
        }
        Ok(0)
    }
    fn active(&self) -> bool {
        self.phase != Phase::Idle || self.deferred != 0 || QUEUE.with_borrow(|q| q.head.is_some())
    }
}
impl Drop for State {
    fn drop(&mut self) {
        // Thread teardown is not a language safe point. Release protections
        // and raw queue ownership, without starting a new trial.
        while let Some(ptr) = self.first {
            let e = unsafe { Box::from_raw(ptr.as_ptr()) };
            self.first = e.next;
            unsafe { &*(e.word as *const Allocation) }.trial.set(None);
            unsafe { Rc::decrement_strong_count(e.word as *const Allocation) };
        }
        while self.deferred != 0 {
            let word = self.deferred;
            self.deferred = unsafe { &*(word as *const Allocation) }
                .next_drop
                .replace(0);
            unsafe { Rc::decrement_strong_count(word as *const Allocation) };
        }
    }
}

fn slice(limit: usize) -> Result<Word, i32> {
    if !pending() {
        return Ok(0);
    }
    #[cfg(feature = "gc-metrics")]
    let clock = std::time::Instant::now();
    STATE.with_borrow_mut(|s| {
        let mut result = 0;
        let mut work = 0;
        let mut error = None;
        while work < limit && s.active() {
            work += 1;
            match s.unit() {
                Ok(n) => result += n,
                Err(err) => {
                    error = Some(err);
                    break;
                }
            }
        }
        WAKE.with(|wake| wake.set(s.active()));
        metric!(m, {
            m.slices += 1;
            m.work += work;
            m.max_work = m.max_work.max(work);
            m.finalized += result;
        });
        #[cfg(feature = "gc-metrics")]
        metric!(
            m,
            m.max_pause_ns = m.max_pause_ns.max(clock.elapsed().as_nanos())
        );
        error.map_or(Ok(result as Word), Err)
    })
}
pub(super) fn collect() -> Result<Word, i32> {
    slice(limits().0)
}

#[unsafe(no_mangle)]
pub extern "C" fn xb_gc_safe_point() {
    if !pending() {
        return;
    }
    COUNTDOWN.with(|count| {
        let Some(n) = count.get().checked_sub(1) else {
            return;
        };
        if n == 0 {
            count.set(limits().1);
            let _ = collect();
        } else {
            count.set(n);
        }
    });
}

// Only the terminal entry point calls this. The OS reclaims the remaining
// allocations. Dropping these lists here (or later in TLS destructors) would
// turn the last bounded slice into an unbounded shutdown traversal. Ordinary
// worker-thread teardown keeps its cleanup behavior.
fn terminal_step(abandon: impl FnOnce((Queue, State))) {
    let _ = collect();
    if pending() {
        let queue = QUEUE.replace(Queue::new());
        let state = STATE.replace(State::new());
        WAKE.with(|wake| wake.set(false));
        abandon((queue, state));
    }
    #[cfg(feature = "gc-metrics")]
    if std::env::var_os("XBN_GC_METRICS").is_some_and(|v| v == "1") {
        let m = METRICS.get();
        eprintln!(
            "XBN_GC_METRICS registered={} duplicate={} stale={} popped={} nodes={} slots={} slices={} work={} max_work={} max_pause_ns={} finalized={}",
            m.registered,
            m.duplicate,
            m.stale,
            m.popped,
            m.nodes,
            m.slots,
            m.slices,
            m.work,
            m.max_work,
            m.max_pause_ns,
            m.finalized
        );
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn xb_gc_exit_step() {
    terminal_step(std::mem::forget);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::{Array, Handle, Object, StorageKind, Value};

    fn arr() -> Handle {
        Handle::new(Object::Array(Array {
            elements: vec![],
            shape: vec![0],
            element_storage: StorageKind::Reference.element(),
        }))
    }
    fn edge(from: &Handle, to: &Handle, n: usize) {
        from.changed();
        let mut o = from.borrow_mut();
        let Object::Array(array) = &mut *o else {
            panic!()
        };
        array
            .elements
            .extend((0..n).map(|_| Value::Ref(to.clone())));
        array.shape[0] = array.elements.len();
    }
    fn weak(h: &Handle) -> Weak<Allocation> {
        Rc::downgrade(&*unsafe { observe(h.borrowed_word()) })
    }
    fn finish(limit: usize) -> usize {
        let mut total = 0;
        for _ in 0..100_000 {
            if !pending() {
                return total;
            }
            let before = METRICS.get().work;
            total += slice(limit).unwrap() as usize;
            assert!(METRICS.get().work - before <= limit);
        }
        panic!("pending collection failed to converge");
    }
    fn start() {
        finish(BUDGET);
        METRICS.set(Metrics::default());
        FAIL.set(None);
        COUNTDOWN.set(INTERVAL);
    }

    #[test]
    fn local_cycle_multiple_edges_and_root_outside_the_trial() {
        start();
        let a = arr();
        let b = arr();
        let root = arr();
        edge(&a, &b, 3);
        edge(&b, &a, 1);
        edge(&root, &b, 1);
        let wa = weak(&a);
        let wb = weak(&b);
        drop((a, b));
        assert_eq!(finish(2), 0);
        assert!(wa.strong_count() > 0 && wb.strong_count() > 0);
        drop(root);
        assert_eq!(finish(2), 2);
        assert_eq!((wa.strong_count(), wb.strong_count()), (0, 0));
    }

    #[test]
    fn stale_and_duplicate_candidates_do_not_hold_an_object_alive() {
        start();
        let a = arr();
        let w = weak(&a);
        for _ in 0..10 {
            drop(a.clone());
        }
        assert_eq!(METRICS.get().registered, 1);
        assert_eq!(METRICS.get().duplicate, 9);
        drop(a);
        assert_eq!(w.strong_count(), 0);
        assert!(pending());
        assert_eq!(finish(1), 0);
        assert_eq!(METRICS.get().stale, 1);
        let scalar = Handle::new(Object::Array(Array {
            elements: vec![Value::Word(2)],
            shape: vec![1],
            element_storage: StorageKind::Immediate.element(),
        }));
        drop(scalar.clone());
        drop(scalar);
        assert!(!pending());
    }

    #[test]
    fn a_live_reference_invalidates_scanning_but_unrelated_activity_does_not() {
        start();
        let a = arr();
        let b = arr();
        edge(&a, &a, 30);
        drop(a.clone());
        slice(4).unwrap();
        assert_eq!(STATE.with_borrow(|s| s.slot), 2);
        // No enrolled reference changes: cursor continues.
        drop(b.clone());
        slice(1).unwrap();
        assert_eq!(STATE.with_borrow(|s| s.slot), 3);
        let should_survive = a.clone();
        assert_eq!(slice(1), Ok(0));
        assert!(STATE.with_borrow(|s| s.phase == Phase::Retry));
        drop(a);
        finish(3);
        assert!(should_survive.borrow().gc_slot(0).is_some());
        drop((b, should_survive));
        assert_eq!(finish(3), 1);
    }

    #[test]
    fn reversing_slots_invalidates_the_incremental_edge_cursor() {
        use crate::managed::collections::reorder;
        start();
        let a = arr();
        let b = arr();
        edge(&a, &a, 30);
        edge(&a, &b, 1);
        drop(a.clone());
        slice(4).unwrap();
        assert_eq!(STATE.with_borrow(|s| s.slot), 2);
        reorder(&a, xb_abi::Operation::ArrayReverse).unwrap();
        assert_eq!(slice(1), Ok(0));
        assert!(STATE.with_borrow(|s| s.phase == Phase::Retry));
        let other = weak(&b);
        drop((a, b));
        finish(3);
        assert_eq!(other.strong_count(), 0);
    }

    #[test]
    fn lost_scratch_does_not_detach_and_next_call_retries() {
        start();
        let a = arr();
        let b = arr();
        edge(&a, &b, 1);
        edge(&b, &a, 1);
        let w = weak(&a);
        drop((a, b));
        FAIL.set(Some(1));
        assert_eq!(slice(256), Err(xb_abi::SIZE_OVERFLOW));
        assert!(pending() && w.strong_count() > 0);
        assert_eq!(finish(2), 2);
        assert_eq!(w.strong_count(), 0);
    }

    #[test]
    fn automatic_slices_without_allocation_and_recoverable_error() {
        start();
        let a = arr();
        edge(&a, &a, 1);
        let w = weak(&a);
        drop(a);
        FAIL.set(Some(0));
        for _ in 0..INTERVAL {
            xb_gc_safe_point();
        }
        assert!(pending() && w.strong_count() > 0);
        let slices = METRICS.get().slices;
        for _ in 1..INTERVAL {
            xb_gc_safe_point();
        }
        assert_eq!(METRICS.get().slices, slices);
        xb_gc_safe_point();
        assert!(!pending());
        assert_eq!(w.strong_count(), 0);
    }

    #[test]
    fn large_garbage_graph_stays_within_the_slice_budget() {
        start();
        let a = arr();
        let b = arr();
        let inside = Handle::new(Object::Text("payload".into()));
        edge(&a, &a, 1);
        edge(&a, &b, 64);
        edge(&b, &inside, 300);
        let w = weak(&inside);
        drop((a, b, inside));
        assert_eq!(slice(8), Ok(0));
        assert!(pending());
        assert_eq!(finish(8), 2);
        assert_eq!(w.strong_count(), 0);
        assert!(METRICS.get().slices >= 2 * (1 + 64 + 300) / 8 && METRICS.get().max_work <= 8);
    }
    #[test]
    fn detached_dead_owner_does_not_damage_a_shared_live_descendant() {
        start();
        let garbage = arr();
        let live = arr();
        let inside = arr();
        edge(&garbage, &garbage, 1);
        edge(&garbage, &live, 2);
        edge(&live, &inside, 1);
        edge(&inside, &inside, 1);
        let w_garbage = weak(&garbage);
        let w_inside = weak(&inside);
        drop((garbage, inside));
        assert_eq!(finish(1), 1);
        assert_eq!(w_garbage.strong_count(), 0);
        assert_ne!(live.borrow().gc_slot(0), Some(0));
        drop(live);
        assert_eq!(finish(1), 1);
        assert_eq!(w_inside.strong_count(), 0);
    }

    #[test]
    fn last_live_protection_after_commit_is_a_bounded_drop() {
        start();
        let a = arr();
        let child = arr();
        let tail = arr();
        edge(&a, &a, 1);
        edge(&a, &child, 1);
        drop(a);
        while !STATE.with_borrow(|s| s.phase == Phase::Drain) {
            slice(1).unwrap();
        }
        // This live node can still receive new children *after* commit.
        // Its last outside owner vanishes before we release its protection.
        edge(&child, &tail, 500);
        let w = weak(&tail);
        drop((child, tail));
        let before = METRICS.get().slices;
        let _ = finish(1);
        assert_eq!(w.strong_count(), 0);
        assert!(METRICS.get().slices - before >= 500);
        #[cfg(feature = "track-allocations")]
        assert_eq!(crate::managed::ownership::xb_check_allocations(), 0);
    }
    #[test]
    fn shared_leaf_aliases_do_not_restart_a_dead_cycle_trial() {
        start();
        let cycle = arr();
        let text = Handle::new(Object::Text("shared leaf".into()));
        edge(&cycle, &text, 1);
        edge(&cycle, &cycle, 40);
        let w = weak(&cycle);
        drop(cycle);
        for _ in 0..512 {
            if !pending() {
                break;
            }
            slice(1).unwrap();
            drop(text.clone());
        }
        assert!(
            !pending(),
            "an outside alias to a leaf must not starve the trial"
        );
        assert_eq!(w.strong_count(), 0);
        assert_eq!(METRICS.get().nodes, 1);
        assert!(matches!(&*text.borrow(),Object::Text(t) if t.as_str()=="shared leaf"));

        let rooted = arr();
        edge(&rooted, &rooted, 1);
        edge(&rooted, &text, 1);
        drop(rooted.clone());
        assert_eq!(finish(1), 0);
        assert_eq!(rooted.borrow().gc_slot(1), Some(text.borrowed_word()));
        drop(rooted);
        assert_eq!(finish(1), 1);
    }

    #[test]
    fn process_exit_detaches_pending_lists_after_at_most_one_slice() {
        start();
        let cycle = arr();
        edge(&cycle, &cycle, BUDGET * 3);
        let w = weak(&cycle);
        drop(cycle);
        for _ in 0..BUDGET * 2 {
            let stale = arr();
            drop(stale.clone());
            drop(stale);
        }
        slice(1).unwrap();
        let start_work = METRICS.get().work;
        let mut residual = None;
        terminal_step(|lists| residual = Some(lists));
        let (queue, state) = residual.expect("the last step must not drain the pending graph");
        assert!(queue.head.is_some() && state.first.is_some());
        assert!(METRICS.get().work - start_work <= BUDGET);
        assert!(QUEUE.with_borrow(|q| q.head.is_none()));
        assert!(STATE.with_borrow(|s| s.first.is_none() && s.phase == Phase::Idle));
        assert!(!pending());
        // A real process abandons the returned lists. Reattach only in this
        // test so the normal test runner can check the final reference count.
        QUEUE.set(queue);
        STATE.set(state);
        WAKE.with(|wake| wake.set(true));
        assert_eq!(finish(BUDGET), 1);
        assert_eq!(w.strong_count(), 0);
    }
}
