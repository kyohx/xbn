//! Thread transport owns no language heap references. Graph edges are indices.
use super::threads::{Receiver, Sender};
use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy)]
enum Edge {
    Word(Word),
    Ref(usize),
    Record(usize),
    Optional(Option<usize>),
}

// JSON is a tree of owned Rust values. Flatten it as well so that
// transportation and destruction of deep native trees do not recurse.
enum JsonNode {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Array(Vec<usize>),
    Object(Vec<(String, usize)>),
}
struct JsonWire(Vec<JsonNode>);
impl JsonWire {
    fn encode(json: &standard::Json) -> Self {
        use standard::Json;
        let mut pending = vec![json];
        let mut nodes = vec![];
        while nodes.len() < pending.len() {
            let node = match pending[nodes.len()] {
                Json::Null => JsonNode::Null,
                Json::Bool(b) => JsonNode::Bool(*b),
                Json::Int(n) => JsonNode::Int(*n),
                Json::Float(n) => JsonNode::Float(*n),
                Json::Text(t) => JsonNode::Text(t.clone()),
                Json::Array(items) => JsonNode::Array(
                    items
                        .iter()
                        .map(|v| {
                            let i = pending.len();
                            pending.push(v);
                            i
                        })
                        .collect(),
                ),
                Json::Object(items) => JsonNode::Object(
                    items
                        .iter()
                        .map(|(k, v)| {
                            let i = pending.len();
                            pending.push(v);
                            (k.clone(), i)
                        })
                        .collect(),
                ),
            };
            nodes.push(node);
        }
        Self(nodes)
    }
    fn decode(&self) -> standard::Json {
        use standard::Json;
        let mut values: Vec<Option<Json>> = (0..self.0.len()).map(|_| None).collect();
        for (i, node) in self.0.iter().enumerate().rev() {
            let value = match node {
                JsonNode::Null => Json::Null,
                JsonNode::Bool(b) => Json::Bool(*b),
                JsonNode::Int(n) => Json::Int(*n),
                JsonNode::Float(n) => Json::Float(*n),
                JsonNode::Text(t) => Json::Text(t.clone()),
                JsonNode::Array(indices) => {
                    Json::Array(indices.iter().map(|&j| values[j].take().unwrap()).collect())
                }
                JsonNode::Object(entries) => Json::Object(
                    entries
                        .iter()
                        .map(|(k, j)| (k.clone(), values[*j].take().unwrap()))
                        .collect(),
                ),
            };
            values[i] = Some(value);
        }
        values[0].take().unwrap()
    }
}

enum Node {
    Array(Vec<Edge>, Vec<usize>, ElementStorage),
    Record(Vec<Edge>),
    Optional(Edge),
    Dict(Vec<(Edge, Edge)>, ElementStorage, ElementStorage),
    Set(Vec<Edge>, ElementStorage),
    Text(String),
    Bytes(Vec<u8>),
    Json(JsonWire),
    Regex(String),
    DateTime(chrono::DateTime<chrono::Utc>),
    Duration(chrono::TimeDelta),
    Exception(exceptions::Exception),
    Sender(Sender),
    Receiver(Receiver),
    TcpConnection(standard::TcpConnection),
    UdpEndpoint(standard::UdpEndpoint),
    TcpListener(standard::TcpListenerResource),
}

pub(super) struct Graph {
    root: Edge,
    nodes: Vec<(Node, bool)>,
}

struct Encoder {
    indices: HashMap<Word, usize>,
    pending: Vec<Handle>,
    endpoints: bool,
}

impl Encoder {
    fn index(&mut self, h: &Handle) -> usize {
        let next = self.pending.len();
        *self.indices.entry(h.borrowed_word()).or_insert_with(|| {
            self.pending.push(h.clone());
            next
        })
    }

    fn edge(&mut self, v: &Value) -> Edge {
        match v {
            Value::Word(w) => Edge::Word(*w),
            Value::Ref(h) => Edge::Ref(self.index(h)),
            Value::Record(h) => Edge::Record(self.index(h)),
            Value::Nullable(h) => Edge::Optional(h.as_ref().map(|h| self.index(h))),
        }
    }

    fn node(&mut self, v: &Object) -> Result<Node, i32> {
        Ok(match v {
            Object::Array(a) => Node::Array(
                a.elements.iter().map(|v| self.edge(v)).collect(),
                a.shape.clone(),
                a.element_storage,
            ),
            Object::Record(f) => Node::Record(f.iter().map(|v| self.edge(v)).collect()),
            Object::Optional(v) => Node::Optional(self.edge(v)),
            Object::Dict(d) => {
                let (k, v) = d.copy_storage();
                Node::Dict(
                    d.iter()
                        .map(|(a, b)| (self.edge(a), self.edge(b)))
                        .collect(),
                    k,
                    v,
                )
            }
            Object::Set(s) => Node::Set(
                s.items.iter().map(|v| self.edge(v)).collect(),
                s.copy_storage(),
            ),
            Object::Text(t) => Node::Text(t.as_str().to_owned()),
            Object::Bytes(b) => Node::Bytes(b.clone()),
            Object::Json(j) => Node::Json(JsonWire::encode(j)),
            Object::Regex(r) => Node::Regex(r.as_str().to_owned()),
            Object::DateTime(d) => Node::DateTime(*d),
            Object::Duration(d) => Node::Duration(*d),
            Object::Exception(e) => Node::Exception(e.clone()),
            Object::ThreadResource(_) if self.endpoints => {
                if let Some(s) = v.thread_ref::<Sender>() {
                    Node::Sender(s.share()?)
                } else if let Some(r) = v.thread_ref::<Receiver>() {
                    Node::Receiver(r.share()?)
                } else if let Some(socket) = v.thread_ref::<standard::TcpConnection>() {
                    Node::TcpConnection(socket.clone())
                } else if let Some(socket) = v.thread_ref::<standard::UdpEndpoint>() {
                    Node::UdpEndpoint(socket.clone())
                } else if let Some(listener) = v.thread_ref::<standard::TcpListenerResource>() {
                    Node::TcpListener(listener.clone())
                } else {
                    return Err(VALUE_ERROR);
                }
            }
            _ => return Err(VALUE_ERROR),
        })
    }
}

impl Graph {
    // Only invoked at worker start, never for ordinary channel payloads.
    // Weak references do not prolong the connection after argument cleanup.
    pub(super) fn socket_refs(&self) -> Vec<standard::WeakSocket> {
        self.nodes
            .iter()
            .filter_map(|(node, _)| match node {
                Node::TcpConnection(socket) => Some(socket.downgrade()),
                Node::UdpEndpoint(socket) => Some(socket.downgrade()),
                Node::TcpListener(listener) => Some(listener.downgrade()),
                _ => None,
            })
            .collect()
    }

    /// The generated caller provides a live, type-checked word. Managed values
    /// are borrowed; this does not invoke value-record cloning or constructors.
    pub(super) unsafe fn encode(
        word: Word,
        storage: ElementStorage,
        endpoints: bool,
    ) -> Result<Self, i32> {
        let root = match storage.kind() {
            StorageKind::Immediate => Value::Word(word),
            StorageKind::Reference => {
                Value::Ref(unsafe { Handle::acquire(word) }.ok_or(VALUE_ERROR)?)
            }
            StorageKind::Record => {
                Value::Record(unsafe { Handle::acquire(word) }.ok_or(VALUE_ERROR)?)
            }
            StorageKind::Optional => Value::Nullable(unsafe { Handle::acquire(word) }),
        };
        let mut encoder = Encoder {
            indices: HashMap::new(),
            pending: vec![],
            endpoints,
        };
        let root = encoder.edge(&root);
        let mut nodes = vec![];
        while nodes.len() < encoder.pending.len() {
            let h = encoder.pending[nodes.len()].clone();
            let node = encoder.node(&h.borrow())?;
            nodes.push((node, h.tracked));
        }
        Ok(Self { root, nodes })
    }

    /// Allocate every target identity first, then install edges. Failed
    /// restoration never publishes a value and breaks any partial cycles.
    pub(super) fn decode(&self) -> Result<Word, i32> {
        let mut heap = Restore {
            handles: Vec::new(),
            committed: false,
        };
        heap.handles
            .try_reserve_exact(self.nodes.len())
            .map_err(|_| SIZE_OVERFLOW)?;
        for (node, tracked) in &self.nodes {
            let value = match node {
                Node::Array(_, shape, storage) => Object::Array(Array {
                    elements: vec![],
                    shape: shape.clone(),
                    element_storage: *storage,
                }),
                Node::Record(_) => Object::Record(vec![]),
                Node::Optional(_) => Object::Optional(Value::Word(0)),
                Node::Dict(_, k, v) => Object::Dict(Dict::empty_copy(*k, *v)),
                Node::Set(_, storage) => Object::Set(Set::empty_copy(*storage)),
                Node::Text(t) => Object::Text(t.clone().into()),
                Node::Bytes(b) => Object::Bytes(b.clone()),
                Node::Json(j) => Object::Json(j.decode()),
                Node::Regex(r) => Object::Regex(regex::Regex::new(r).map_err(|_| VALUE_ERROR)?),
                Node::DateTime(d) => Object::DateTime(*d),
                Node::Duration(d) => Object::Duration(*d),
                Node::Exception(e) => Object::Exception(e.clone()),
                Node::Sender(s) => Object::thread_resource(s.share()?),
                Node::Receiver(r) => Object::thread_resource(r.share()?),
                Node::TcpConnection(socket) => Object::thread_resource(socket.clone()),
                Node::UdpEndpoint(socket) => Object::thread_resource(socket.clone()),
                Node::TcpListener(listener) => Object::thread_resource(listener.clone()),
            };
            heap.handles.push(Handle::new_classified(value, *tracked));
        }
        for ((node, _), h) in self.nodes.iter().zip(&heap.handles) {
            let mut out = h.borrow_mut();
            match (node, &mut *out) {
                (Node::Array(e, _, _), Object::Array(a)) => {
                    a.elements
                        .try_reserve_exact(e.len())
                        .map_err(|_| SIZE_OVERFLOW)?;
                    a.elements.extend(e.iter().map(|e| heap.value(*e)));
                }
                (Node::Record(e), Object::Record(r)) => {
                    r.try_reserve_exact(e.len()).map_err(|_| SIZE_OVERFLOW)?;
                    r.extend(e.iter().map(|e| heap.value(*e)));
                }
                (Node::Optional(e), Object::Optional(v)) => *v = heap.value(*e),
                (Node::Dict(e, _, _), Object::Dict(d)) => {
                    for (k, v) in e {
                        d.insert_copy(heap.value(*k), heap.value(*v))?;
                    }
                }
                (Node::Set(e, _), Object::Set(s)) => {
                    for k in e {
                        s.insert_copy(heap.value(*k))?;
                    }
                }
                _ => {}
            }
        }
        let root = heap.value(self.root).into_word();
        heap.committed = true;
        Ok(root)
    }
}

struct Restore {
    handles: Vec<Handle>,
    committed: bool,
}

impl Restore {
    fn value(&self, edge: Edge) -> Value {
        match edge {
            Edge::Word(w) => Value::Word(w),
            Edge::Ref(i) => Value::Ref(self.handles[i].clone()),
            Edge::Record(i) => Value::Record(self.handles[i].clone()),
            Edge::Optional(i) => Value::Nullable(i.map(|i| self.handles[i].clone())),
        }
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        if !self.committed {
            for h in &self.handles {
                let old = std::mem::replace(&mut *h.borrow_mut(), Object::Record(vec![]));
                if let Object::Json(json) = old {
                    let mut drain = standard::JsonDrain::new(json);
                    while drain.step() {}
                } else {
                    drop(old);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exception_values_copy_frames_and_aliases_into_an_independent_heap() {
        let mut pending = 0;
        let origin = b"worker.xbn:3:4";
        let caller = b"worker.xbn:10:5";
        unsafe {
            exceptions::xb_record_failure(
                VALUE_ERROR,
                origin.as_ptr(),
                origin.len(),
                0,
                &mut pending,
            );
            exceptions::xb_record_failure(
                xb_abi::EXCEPTION_SIGNAL,
                caller.as_ptr(),
                caller.len(),
                1,
                &mut pending,
            );
        }
        let error = unsafe { Handle::from_owned_word(pending) }.unwrap();
        let expected = match &*error.borrow() {
            Object::Exception(e) => e.clone(),
            _ => panic!("exception expected"),
        };
        let old_word = error.borrowed_word();
        let optional = Handle::new(Object::Optional(Value::Ref(error.clone())));
        let root = Handle::new(Object::Record(vec![
            Value::Ref(error.clone()),
            Value::Nullable(Some(optional)),
            Value::Ref(error.clone()),
        ]));
        let graph =
            unsafe { Graph::encode(root.borrowed_word(), StorageKind::Record.element(), false) }
                .unwrap();
        std::thread::spawn(move || {
            gc::mark_worker();
            let root = unsafe { Handle::from_owned_word(graph.decode().unwrap()) }.unwrap();
            let record = root.borrow();
            let Object::Record(fields) = &*record else {
                panic!()
            };
            let Some(copied) = fields[0].owned_handle() else {
                panic!()
            };
            assert_ne!(copied.borrowed_word(), old_word);
            assert_eq!(fields[0].borrowed_word(), fields[2].borrowed_word());
            let optional = fields[1].owned_handle().unwrap().borrow();
            let Object::Optional(inner) = &*optional else {
                panic!()
            };
            assert_eq!(inner.borrowed_word(), copied.borrowed_word());
            let e = copied.borrow();
            let Object::Exception(e) = &*e else { panic!() };
            assert_eq!(e, &expected);
        })
        .join()
        .unwrap();
        drop((root, error));
        while gc::pending() {
            gc::collect().unwrap();
        }
    }

    #[test]
    fn alias_cycle_is_independent() {
        let h = Handle::new_classified(Object::Record(vec![]), true);
        *h.borrow_mut() = Object::Record(vec![
            Value::Ref(h.clone()),
            Value::Ref(h.clone()),
            Value::Word(7),
        ]);
        let graph =
            unsafe { Graph::encode(h.borrowed_word(), StorageKind::Reference.element(), false) }
                .unwrap();
        let copy = std::thread::spawn(move || {
            let copy = graph.decode().unwrap();
            let h = unsafe { Handle::from_owned_word(copy) }.unwrap();
            let mut rec = h.borrow_mut();
            let Object::Record(v) = &mut *rec else {
                panic!()
            };
            assert_eq!(v[0].borrowed_word(), copy);
            assert_eq!(v[1].borrowed_word(), copy);
            v[2] = Value::Word(8);
            v.clear();
            drop(rec);
            drop(h);
            while gc::pending() {
                gc::collect().unwrap();
            }
        });
        copy.join().unwrap();
        let mut rec = h.borrow_mut();
        let Object::Record(v) = &mut *rec else {
            panic!()
        };
        assert_eq!(v[2].borrowed_word(), 7);
        v.clear();
    }

    #[test]
    fn failed_restore_breaks_partial_cycle() {
        std::thread::spawn(|| {
            gc::mark_worker();
            let graph = Graph::malformed_for_test();
            assert_eq!(graph.decode(), Err(VALUE_ERROR));
            while gc::pending() {
                gc::collect().unwrap();
            }
            assert_eq!(ownership::xb_check_allocations(), 0);
        })
        .join()
        .unwrap();
    }
    #[test]
    fn deep_json_wire_does_not_recurse() {
        use standard::Json;
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let mut source = Json::Int(17);
                for _ in 0..4096 {
                    source = Json::Array(vec![source]);
                }
                let wire = JsonWire::encode(&source);
                let copy = wire.decode();
                let mut cursor = &copy;
                for _ in 0..4096 {
                    let Json::Array(parts) = cursor else { panic!() };
                    cursor = &parts[0];
                }
                assert!(matches!(cursor, Json::Int(17)));
                // Use the runtime's nonrecursive native-tree drain in the test.
                for root in [source, copy] {
                    let mut drain = standard::JsonDrain::new(root);
                    while drain.step() {}
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

#[cfg(test)]
impl Graph {
    pub(super) fn malformed_with_sockets_for_test(tcp: standard::TcpConnection, udp: standard::UdpEndpoint, listener: standard::TcpListenerResource) -> Self {
        let mut graph = Self::malformed_for_test();
        for node in [Node::TcpConnection(tcp), Node::UdpEndpoint(udp), Node::TcpListener(listener)] {
            let index = graph.nodes.len();
            graph.nodes.push((node, false));
            let Node::Record(fields) = &mut graph.nodes[0].0 else { unreachable!() };
            fields.push(Edge::Ref(index));
        }
        graph
    }

    pub(super) fn malformed_for_test() -> Self {
        // A repeated key is rejected after another target has acquired a
        // cyclic reference. This injects a recoverable failure after publish
        // would otherwise have become possible.
        let storage = StorageKind::Immediate.element();
        Self {
            root: Edge::Ref(0),
            nodes: vec![
                (Node::Record(vec![Edge::Ref(0), Edge::Ref(1)]), true),
                (
                    Node::Dict(
                        vec![
                            (Edge::Word(1), Edge::Word(2)),
                            (Edge::Word(1), Edge::Word(3)),
                        ],
                        storage,
                        storage,
                    ),
                    false,
                ),
            ],
        }
    }
}
