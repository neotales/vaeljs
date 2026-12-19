//! Engine-neutral, bounded structured-clone values and per-isolate worker state.
//!
//! This module deliberately has no Tokio or JavaScript-engine dependency.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

/// Maximum number of live workers in one worker tree, including the main thread's
/// direct and transitive `Worker` children.
pub const MAX_ACTIVE_WORKERS: usize = 16;
/// Maximum worker nesting depth. A main-thread `Worker` has depth 1, so a
/// worker at depth 4 cannot create another worker.
pub const MAX_WORKER_DEPTH: u32 = 4;
/// Maximum number of queued values on one message port.
pub const MAX_QUEUED_MESSAGES: usize = 1024;
/// Maximum aggregate queued payload bytes on one message port.
pub const MAX_QUEUED_BYTES: usize = 16 * 1024 * 1024;
/// Maximum number of values in one structured-clone tree.
pub const MAX_WORKER_VALUE_NODES: usize = 65_536;
/// Maximum aggregate payload bytes in one structured-clone tree.
pub const MAX_WORKER_VALUE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum structured-clone nesting depth.
pub const MAX_WORKER_VALUE_DEPTH: usize = 128;
/// Maximum number of shared `environmentData` entries in one worker group.
pub const MAX_ENV_DATA_ENTRIES: usize = 1024;
/// Maximum accounted bytes in one shared `environmentData` map.
pub const MAX_ENV_DATA_BYTES: usize = 1024 * 1024;
/// Maximum number of broadcast subscribers fanned out in one [`WorkerGroupState::broadcast_post`].
pub const MAX_BROADCAST_SUBSCRIBERS: usize = 256;
/// Maximum number of distinct broadcast channel names in one worker tree.
pub const MAX_BROADCAST_CHANNEL_NAMES: usize = 1024;
/// Maximum aggregate broadcast channel-name bytes (distinct names) in one tree.
pub const MAX_BROADCAST_NAME_BYTES_TOTAL: usize = 16 * 1024 * 1024;
/// Maximum length of a single broadcast channel name.
pub const MAX_BROADCAST_NAME_BYTES: usize = 16 * 1024 * 1024;
/// Maximum total broadcast subscribers across one worker tree.
pub const MAX_BROADCAST_TOTAL_SUBSCRIBERS: usize = 4096;
/// Maximum aggregate queued broadcast payload bytes across one worker tree.
pub const MAX_BROADCAST_QUEUED_BYTES: usize = 64 * 1024 * 1024;
/// Maximum worker `options.name` size in bytes (NWT-05), matching the
/// Lite bridge cap on both engines.
pub const MAX_WORKER_NAME_BYTES: usize = 4 * 1024;

/// Node exposes the main thread as `threadId === 0`; worker IDs start at one.
pub const MAIN_THREAD_ID: u64 = 0;

static NEXT_WORKER_THREAD_ID: AtomicU64 = AtomicU64::new(1);

fn next_worker_thread_id() -> u64 {
    NEXT_WORKER_THREAD_ID.fetch_add(1, Ordering::Relaxed)
}

/// Engine-neutral structured-clone intermediate representation.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkerValue {
    /// JavaScript `undefined`.
    Undefined,
    /// JavaScript `null`.
    Null,
    /// Boolean.
    Bool(bool),
    /// IEEE-754 number.
    Number(f64),
    /// UTF-8 string.
    String(String),
    /// Arbitrary precision integer, stored as a sign and little-endian 64-bit
    /// magnitude limbs.
    ///
    /// Binary limbs keep conversion linear in the operand size. An empty
    /// `words` vector represents zero; `negative` is meaningful only when the
    /// magnitude is non-zero.
    BigInt {
        /// True for a negative value.
        negative: bool,
        /// Little-endian magnitude limbs.
        words: Vec<u64>,
    },
    /// Milliseconds since Unix epoch.
    Date(f64),
    /// Regular expression source and flags.
    RegExp {
        /// Pattern body.
        source: String,
        /// Regular expression flags.
        flags: String,
    },
    /// Error name, message and optional stack.
    Error {
        /// Error class name.
        name: String,
        /// Error message.
        message: String,
        /// Optional stack trace.
        stack: Option<String>,
    },
    /// Transferable byte buffer.
    ArrayBuffer(Vec<u8>),
    /// Typed-array element type over a backing buffer (NWT-11).
    TypedArray {
        /// Typed-array element kind.
        kind: String,
        /// Full backing-buffer bytes. Empty when `buffer_node` is set
        /// (graph mode): the backing buffer then lives in the referenced
        /// graph node so sibling views keep sharing one buffer.
        bytes: Vec<u8>,
        /// Byte offset of the view inside its backing buffer.
        byte_offset: usize,
        /// Visible byte length of the view.
        byte_length: usize,
        /// Graph node index of the backing `ArrayBuffer` node, if any.
        buffer_node: Option<u64>,
    },
    /// DataView over a backing buffer (NWT-11).
    DataView {
        /// Full backing-buffer bytes (see [`Self::TypedArray`]).
        bytes: Vec<u8>,
        /// Byte offset of the view inside its backing buffer.
        byte_offset: usize,
        /// Visible byte length of the view.
        byte_length: usize,
        /// Graph node index of the backing `ArrayBuffer` node, if any.
        buffer_node: Option<u64>,
    },
    /// Ordered array values.
    Array(Vec<Self>),
    /// String-keyed object properties.
    Object(Vec<(String, Self)>),
    /// Ordered map entries.
    Map(Vec<(Self, Self)>),
    /// Ordered set values.
    Set(Vec<Self>),
    /// MessagePort identity.
    Port(u64),
    /// Reference to another node in the enclosing [`WorkerGraph`].
    ///
    /// A bare tree cannot contain references; [`WorkerValue::validate`] rejects
    /// this variant. [`WorkerGraph::validate`] resolves references and bounds
    /// cycles, so cyclic object graphs stay representable.
    Node(u64),
    /// Bounded structured-clone graph preserving cycles and shared identity.
    Graph(Box<WorkerGraph>),
}

impl WorkerValue {
    /// Validate the clone tree against the public structural limits.
    pub fn validate(&self) -> Result<(), CloneLimitError> {
        let mut nodes = 0;
        let mut bytes = 0;
        self.visit(0, &mut nodes, &mut bytes)
    }

    /// Return the approximate encoded payload size in bytes.
    ///
    /// This is the same accounting [`Self::validate`] applies to
    /// [`MAX_WORKER_VALUE_BYTES`]. It returns an over-budget sentinel if nesting
    /// depth exceeds [`MAX_WORKER_VALUE_DEPTH`] or node count exceeds the bound,
    /// without recursing past the depth limit.
    pub fn encoded_len(&self) -> usize {
        self.checked_encoded_len()
            .unwrap_or(MAX_WORKER_VALUE_BYTES.saturating_add(1))
    }

    /// Computes the approximate encoded payload size in bytes iteratively,
    /// failing with [`CloneLimitError`] if depth exceeds
    /// [`MAX_WORKER_VALUE_DEPTH`] or traversal steps exceed the clone bound.
    pub fn checked_encoded_len(&self) -> Result<usize, CloneLimitError> {
        const MAX_STEPS: usize = MAX_WORKER_VALUE_NODES * 16;
        let mut total = 0usize;
        let mut steps = 0usize;
        let mut stack: Vec<(usize, bool, &Self)> = vec![(0, false, self)];
        while let Some((depth, in_graph, value)) = stack.pop() {
            if depth > MAX_WORKER_VALUE_DEPTH {
                return Err(CloneLimitError::Depth);
            }
            steps += 1;
            if steps > MAX_STEPS {
                return Err(CloneLimitError::Nodes);
            }
            // Charge each scalar/node so numeric-only messages consume queue budget.
            total = total.saturating_add(16);
            match value {
                Self::String(s) => total = total.saturating_add(s.len()),
                Self::BigInt { words, .. } => {
                    total = total.saturating_add(words.len().saturating_mul(8));
                }
                Self::RegExp { source, flags } => {
                    total = total.saturating_add(source.len().saturating_add(flags.len()));
                }
                Self::Error {
                    name,
                    message,
                    stack: err_stack,
                } => {
                    total = total.saturating_add(
                        name.len()
                            .saturating_add(message.len())
                            .saturating_add(err_stack.as_ref().map_or(0, String::len)),
                    );
                }
                Self::ArrayBuffer(b) => total = total.saturating_add(b.len()),
                Self::DataView { bytes, .. } => total = total.saturating_add(bytes.len()),
                Self::TypedArray { kind, bytes, .. } => {
                    total = total.saturating_add(kind.len().saturating_add(bytes.len()));
                }
                Self::Array(items) | Self::Set(items) => {
                    if items.len() > MAX_STEPS {
                        return Err(CloneLimitError::Nodes);
                    }
                    total = total.saturating_add(items.len().saturating_mul(32));
                    let next_depth = depth + 1;
                    if !items.is_empty() && next_depth > MAX_WORKER_VALUE_DEPTH {
                        return Err(CloneLimitError::Depth);
                    }
                    for item in items.iter().rev() {
                        stack.push((next_depth, false, item));
                    }
                }
                Self::Object(items) => {
                    if items.len() > MAX_STEPS {
                        return Err(CloneLimitError::Nodes);
                    }
                    let next_depth = depth + 1;
                    if !items.is_empty() && next_depth > MAX_WORKER_VALUE_DEPTH {
                        return Err(CloneLimitError::Depth);
                    }
                    for (key, val) in items.iter().rev() {
                        total = total.saturating_add(32).saturating_add(key.len());
                        stack.push((next_depth, false, val));
                    }
                }
                Self::Map(items) => {
                    if items.len() > MAX_STEPS {
                        return Err(CloneLimitError::Nodes);
                    }
                    let next_depth = depth + 1;
                    if !items.is_empty() && next_depth > MAX_WORKER_VALUE_DEPTH {
                        return Err(CloneLimitError::Depth);
                    }
                    for (key, val) in items.iter().rev() {
                        total = total.saturating_add(32);
                        stack.push((next_depth, false, val));
                        stack.push((next_depth, false, key));
                    }
                }
                Self::Undefined
                | Self::Null
                | Self::Bool(_)
                | Self::Number(_)
                | Self::Date(_)
                | Self::Port(_)
                | Self::Node(_) => {}
                Self::Graph(graph) => {
                    if graph.nodes().len() > MAX_WORKER_VALUE_NODES {
                        return Err(CloneLimitError::Nodes);
                    }
                    let child_depth = if in_graph { depth + 1 } else { depth };
                    if !graph.nodes().is_empty() && child_depth > MAX_WORKER_VALUE_DEPTH {
                        return Err(CloneLimitError::Depth);
                    }
                    for node in graph.nodes().iter().rev() {
                        if let Self::Node(_) = node {
                            steps += 1;
                            if steps > MAX_STEPS {
                                return Err(CloneLimitError::Nodes);
                            }
                            total = total.saturating_add(16);
                        } else {
                            stack.push((child_depth, true, node));
                        }
                    }
                }
            }
        }
        Ok(total)
    }

    fn visit(
        &self,
        depth: usize,
        nodes: &mut usize,
        bytes: &mut usize,
    ) -> Result<(), CloneLimitError> {
        if let Self::Graph(graph) = self {
            return graph.validate_at(depth, nodes, bytes);
        }
        *nodes += 1;
        if *nodes > MAX_WORKER_VALUE_NODES {
            return Err(CloneLimitError::Nodes);
        }
        if depth > MAX_WORKER_VALUE_DEPTH {
            return Err(CloneLimitError::Depth);
        }
        account_bytes(bytes, 16)?;
        match self {
            Self::String(s) => account_bytes(bytes, s.len())?,
            Self::BigInt { words, .. } => {
                account_bytes(bytes, words.len().saturating_mul(8))?;
            }
            Self::RegExp { source, flags } => account_bytes(bytes, source.len() + flags.len())?,
            Self::Error {
                name,
                message,
                stack,
            } => {
                account_bytes(
                    bytes,
                    name.len() + message.len() + stack.as_ref().map_or(0, String::len),
                )?;
            }
            Self::ArrayBuffer(b) => account_bytes(bytes, b.len())?,
            Self::DataView {
                bytes: b,
                byte_offset,
                byte_length,
                buffer_node,
            } => {
                if buffer_node.is_some() {
                    return Err(CloneLimitError::Reference);
                }
                if byte_offset.saturating_add(*byte_length) > b.len() {
                    return Err(CloneLimitError::Bytes);
                }
                account_bytes(bytes, b.len())?;
            }
            Self::TypedArray {
                kind,
                bytes: b,
                byte_offset,
                byte_length,
                buffer_node,
            } => {
                if buffer_node.is_some() {
                    return Err(CloneLimitError::Reference);
                }
                if byte_offset.saturating_add(*byte_length) > b.len() {
                    return Err(CloneLimitError::Bytes);
                }
                if byte_offset % typed_array_element_size(kind) != 0
                    || byte_length % typed_array_element_size(kind) != 0
                {
                    return Err(CloneLimitError::Bytes);
                }
                account_bytes(bytes, kind.len() + b.len())?;
            }
            Self::Array(items) | Self::Set(items) => {
                for item in items {
                    account_bytes(bytes, 32)?;
                    item.visit(depth + 1, nodes, bytes)?;
                }
            }
            Self::Object(items) => {
                for (key, value) in items {
                    account_bytes(bytes, 32)?;
                    account_bytes(bytes, key.len())?;
                    value.visit(depth + 1, nodes, bytes)?;
                }
            }
            Self::Map(items) => {
                for (key, value) in items {
                    account_bytes(bytes, 32)?;
                    key.visit(depth + 1, nodes, bytes)?;
                    value.visit(depth + 1, nodes, bytes)?;
                }
            }
            Self::Node(_) => return Err(CloneLimitError::Reference),
            _ => {}
        }
        Ok(())
    }
}

/// Element size for a typed-array kind name; unknown kinds report 1 so the
/// alignment check stays permissive and rehydration rejects them instead.
fn typed_array_element_size(kind: &str) -> usize {
    match kind {
        "Int16Array" | "Uint16Array" | "Float16Array" => 2,
        "Int32Array" | "Uint32Array" | "Float32Array" => 4,
        "Float64Array" | "BigInt64Array" | "BigUint64Array" => 8,
        _ => 1,
    }
}

fn account_bytes(total: &mut usize, amount: usize) -> Result<(), CloneLimitError> {
    *total = total.saturating_add(amount);
    if *total > MAX_WORKER_VALUE_BYTES {
        Err(CloneLimitError::Bytes)
    } else {
        Ok(())
    }
}

/// Structured-clone limit failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloneLimitError {
    /// More than 65,536 nodes.
    Nodes,
    /// More than 64 MiB of payload.
    Bytes,
    /// Nesting deeper than 128.
    Depth,
    /// A bare [`WorkerValue::Node`] reference appeared outside a
    /// [`WorkerGraph`], or the graph references a missing node.
    Reference,
}

/// A bounded structured-clone graph that can represent cycles.
///
/// Containers in `nodes` hold [`WorkerValue::Node`] references by index, so a
/// recursive object is one node whose child points back at it instead of
/// recursing forever. A non-cyclic value is a one-node graph whose root is the
/// value itself; [`WorkerGraph::from_value`] wraps one.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkerGraph {
    nodes: Vec<WorkerValue>,
    root: u64,
}

impl WorkerGraph {
    /// Wrap one tree value as a one-node graph.
    pub fn from_value(value: WorkerValue) -> Self {
        Self {
            nodes: vec![value],
            root: 0,
        }
    }

    /// Construct a graph from an explicit node table and root index.
    pub fn new(nodes: Vec<WorkerValue>, root: u64) -> Self {
        Self { nodes, root }
    }

    /// The graph's root node index.
    pub fn root(&self) -> u64 {
        self.root
    }

    /// The graph's node table.
    pub fn nodes(&self) -> &[WorkerValue] {
        &self.nodes
    }

    /// Validate the graph against node, depth and byte limits.
    ///
    /// References may point forwards or backwards; cycles are counted once and
    /// do not recurse. An out-of-range reference, unreachable padding node, or
    /// bare tree containing [`WorkerValue::Node`] fails with
    /// [`CloneLimitError::Reference`].
    pub fn validate(&self) -> Result<(), CloneLimitError> {
        let mut nodes = 0usize;
        let mut bytes = 0usize;
        self.validate_at(0, &mut nodes, &mut bytes)
    }

    fn validate_at(
        &self,
        depth: usize,
        nodes: &mut usize,
        bytes: &mut usize,
    ) -> Result<(), CloneLimitError> {
        if depth > MAX_WORKER_VALUE_DEPTH {
            return Err(CloneLimitError::Depth);
        }
        if self.nodes.is_empty() {
            return Err(CloneLimitError::Reference);
        }
        let remaining_nodes = MAX_WORKER_VALUE_NODES.saturating_sub(*nodes);
        if self.nodes.len() > remaining_nodes {
            return Err(CloneLimitError::Nodes);
        }
        let mut visiting = vec![false; self.nodes.len()];
        let mut done = vec![false; self.nodes.len()];
        self.visit_node(self.root, depth, nodes, bytes, &mut visiting, &mut done)?;
        if done.iter().any(|&visited| !visited) {
            return Err(CloneLimitError::Reference);
        }
        Ok(())
    }

    fn visit_node(
        &self,
        id: u64,
        depth: usize,
        nodes: &mut usize,
        bytes: &mut usize,
        visiting: &mut [bool],
        done: &mut [bool],
    ) -> Result<(), CloneLimitError> {
        let index = usize::try_from(id).map_err(|_| CloneLimitError::Reference)?;
        let value = self.nodes.get(index).ok_or(CloneLimitError::Reference)?;
        if done[index] {
            return Ok(());
        }
        if visiting[index] {
            // A back-edge closes a cycle. The node itself was already counted.
            return Ok(());
        }
        if depth > MAX_WORKER_VALUE_DEPTH {
            return Err(CloneLimitError::Depth);
        }
        visiting[index] = true;
        *nodes += 1;
        if *nodes > MAX_WORKER_VALUE_NODES {
            return Err(CloneLimitError::Nodes);
        }
        account_bytes(bytes, 16)?;
        match value {
            WorkerValue::Node(next) => {
                self.visit_node(*next, depth + 1, nodes, bytes, visiting, done)?;
            }
            WorkerValue::String(s) => {
                account_bytes(bytes, s.len())?;
            }
            WorkerValue::BigInt { words, .. } => {
                account_bytes(bytes, words.len().saturating_mul(8))?;
            }
            WorkerValue::RegExp { source, flags } => {
                account_bytes(bytes, source.len() + flags.len())?;
            }
            WorkerValue::Error {
                name,
                message,
                stack,
            } => {
                account_bytes(
                    bytes,
                    name.len() + message.len() + stack.as_ref().map_or(0, String::len),
                )?;
            }
            WorkerValue::ArrayBuffer(b) => {
                account_bytes(bytes, b.len())?;
            }
            WorkerValue::DataView {
                bytes: b,
                byte_offset,
                byte_length,
                buffer_node,
            } => {
                match buffer_node {
                    Some(buffer_node) => {
                        let target_len = self.buffer_target_len(*buffer_node)?;
                        if byte_offset
                            .checked_add(*byte_length)
                            .is_none_or(|end| end > target_len)
                        {
                            return Err(CloneLimitError::Bytes);
                        }
                    }
                    None => {
                        if byte_offset.saturating_add(*byte_length) > b.len() {
                            return Err(CloneLimitError::Bytes);
                        }
                    }
                }
                account_bytes(bytes, b.len())?;
                if let Some(buffer_node) = buffer_node {
                    self.visit_dependency(
                        &WorkerValue::Node(*buffer_node),
                        depth + 1,
                        nodes,
                        bytes,
                        visiting,
                        done,
                    )?;
                }
            }
            WorkerValue::TypedArray {
                kind,
                bytes: b,
                byte_offset,
                byte_length,
                buffer_node,
            } => {
                let element_size = typed_array_element_size(kind);
                if byte_offset % element_size != 0 || byte_length % element_size != 0 {
                    return Err(CloneLimitError::Bytes);
                }
                match buffer_node {
                    Some(buffer_node) => {
                        let target_len = self.buffer_target_len(*buffer_node)?;
                        if byte_offset
                            .checked_add(*byte_length)
                            .is_none_or(|end| end > target_len)
                        {
                            return Err(CloneLimitError::Bytes);
                        }
                    }
                    None => {
                        if byte_offset.saturating_add(*byte_length) > b.len() {
                            return Err(CloneLimitError::Bytes);
                        }
                    }
                }
                account_bytes(bytes, kind.len() + b.len())?;
                if let Some(buffer_node) = buffer_node {
                    self.visit_dependency(
                        &WorkerValue::Node(*buffer_node),
                        depth + 1,
                        nodes,
                        bytes,
                        visiting,
                        done,
                    )?;
                }
            }
            WorkerValue::Array(items) | WorkerValue::Set(items) => {
                for item in items {
                    account_bytes(bytes, 32)?;
                    self.visit_dependency(item, depth + 1, nodes, bytes, visiting, done)?;
                }
            }
            WorkerValue::Object(items) => {
                for (key, item) in items {
                    account_bytes(bytes, 32)?;
                    account_bytes(bytes, key.len())?;
                    self.visit_dependency(item, depth + 1, nodes, bytes, visiting, done)?;
                }
            }
            WorkerValue::Map(items) => {
                for (key, item) in items {
                    account_bytes(bytes, 32)?;
                    self.visit_dependency(key, depth + 1, nodes, bytes, visiting, done)?;
                    self.visit_dependency(item, depth + 1, nodes, bytes, visiting, done)?;
                }
            }
            WorkerValue::Graph(inner) => {
                inner.validate_at(depth + 1, nodes, bytes)?;
            }
            _ => {}
        }
        visiting[index] = false;
        done[index] = true;
        Ok(())
    }

    /// Byte length of the `ArrayBuffer` node a view references; the target
    /// must exist and actually be an ArrayBuffer node.
    fn buffer_target_len(&self, buffer_node: u64) -> Result<usize, CloneLimitError> {
        let index = usize::try_from(buffer_node).map_err(|_| CloneLimitError::Reference)?;
        match self.nodes.get(index) {
            Some(WorkerValue::ArrayBuffer(bytes)) => Ok(bytes.len()),
            _ => Err(CloneLimitError::Reference),
        }
    }

    fn visit_dependency(
        &self,
        value: &WorkerValue,
        depth: usize,
        nodes: &mut usize,
        bytes: &mut usize,
        visiting: &mut [bool],
        done: &mut [bool],
    ) -> Result<(), CloneLimitError> {
        if let WorkerValue::Node(id) = value {
            self.visit_node(*id, depth, nodes, bytes, visiting, done)
        } else {
            value.visit(depth, nodes, bytes)
        }
    }
}

/// One queued message and its transferred port identities.
#[derive(Clone, Debug, PartialEq)]
pub struct PortMessage {
    /// Cloneable payload.
    pub value: WorkerValue,
    /// Ports transferred with the payload.
    pub transferred_ports: Vec<u64>,
}

impl PortMessage {
    /// Approximate payload size in bytes, used for queue accounting.
    pub fn encoded_len(&self) -> usize {
        self.value
            .encoded_len()
            .saturating_add(self.transferred_ports.len() * std::mem::size_of::<u64>())
    }
}

/// A bounded FIFO queue for one message port.
#[derive(Debug, Default)]
pub struct MessageQueue {
    messages: VecDeque<PortMessage>,
    bytes: usize,
    reserved_messages: usize,
    reserved_bytes: usize,
}

impl MessageQueue {
    /// Create an empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Push one message, enforcing [`MAX_QUEUED_MESSAGES`] and
    /// [`MAX_QUEUED_BYTES`] before the value is retained.
    pub fn push(&mut self, message: PortMessage) -> Result<(), QueueError> {
        if message.value.validate().is_err() {
            return Err(QueueError::Invalid);
        }
        let bytes = message.encoded_len();
        self.try_reserve_bytes(bytes)?;
        self.commit_reserved(message, bytes);
        Ok(())
    }

    /// Reserves one slot and `bytes` of headroom in the queue.
    pub fn try_reserve_bytes(&mut self, bytes: usize) -> Result<(), QueueError> {
        if self.messages.len().saturating_add(self.reserved_messages) >= MAX_QUEUED_MESSAGES {
            return Err(QueueError::Messages);
        }
        if self
            .bytes
            .saturating_add(self.reserved_bytes)
            .saturating_add(bytes)
            > MAX_QUEUED_BYTES
        {
            return Err(QueueError::Bytes);
        }
        self.reserved_messages += 1;
        self.reserved_bytes = self.reserved_bytes.saturating_add(bytes);
        Ok(())
    }

    /// Commits a previously reserved message slot.
    pub fn commit_reserved(&mut self, message: PortMessage, bytes: usize) {
        self.reserved_messages = self.reserved_messages.saturating_sub(1);
        self.reserved_bytes = self.reserved_bytes.saturating_sub(bytes);
        self.bytes = self.bytes.saturating_add(bytes);
        self.messages.push_back(message);
    }

    /// Releases a previously reserved slot without enqueueing a message.
    pub fn release_reserved(&mut self, bytes: usize) {
        self.reserved_messages = self.reserved_messages.saturating_sub(1);
        self.reserved_bytes = self.reserved_bytes.saturating_sub(bytes);
    }

    /// Remove and return the oldest message.
    pub fn pop_front(&mut self) -> Option<PortMessage> {
        let message = self.messages.pop_front()?;
        self.bytes = self.bytes.saturating_sub(message.encoded_len());
        Some(message)
    }

    /// Number of queued messages.
    pub fn len(&self) -> usize {
        self.messages.len()
    }

    /// True when the queue is empty.
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// Aggregate queued payload bytes.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// R3 H3: queued bytes plus bytes reserved by in-flight posts on
    /// other threads. Tree-wide caps must sum this, not `bytes()`,
    /// or concurrent broadcasters can each pass the check against
    /// the same un-reserved total and overshoot the cap.
    pub fn accounted_bytes(&self) -> usize {
        self.bytes().saturating_add(self.reserved_bytes)
    }

    /// True when the queue cannot retain another message of this size without
    /// crossing a limit.
    pub fn is_full_for(&self, bytes: usize) -> bool {
        self.messages.len().saturating_add(self.reserved_messages) >= MAX_QUEUED_MESSAGES
            || self
                .bytes
                .saturating_add(self.reserved_bytes)
                .saturating_add(bytes)
                > MAX_QUEUED_BYTES
    }
}

/// Bounded message queue failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueError {
    /// The payload failed structured-clone validation.
    Invalid,
    /// [`MAX_QUEUED_MESSAGES`] was reached.
    Messages,
    /// [`MAX_QUEUED_BYTES`] would be exceeded.
    Bytes,
}

/// Failure to register a broadcast channel subscriber.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BroadcastError {
    /// The channel already holds [`MAX_BROADCAST_SUBSCRIBERS`] subscribers.
    SubscriberLimit,
}

impl std::fmt::Display for BroadcastError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SubscriberLimit => write!(
                formatter,
                "broadcast channel reached subscriber limit ({MAX_BROADCAST_SUBSCRIBERS})"
            ),
        }
    }
}

impl std::error::Error for BroadcastError {}

/// Reserved slot on a peer [`MessageQueue`] inside a [`WorkerGroupState`].
pub struct GroupMessageReservation {
    group: Arc<WorkerGroupState>,
    peer: u64,
    bytes: usize,
    committed: bool,
}

impl GroupMessageReservation {
    /// Commits a previously reserved message onto the peer port.
    ///
    /// If the peer closed or was removed between reservation and commit, the
    /// reserved budget is released and the message is discarded cleanly so a
    /// post-detach commit cannot fail after sender buffers are transferred.
    pub fn commit(mut self, message: PortMessage) {
        self.committed = true;
        let mut state = self.group.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(target) = state.ports.get_mut(&self.peer) else {
            return;
        };
        if target.closed {
            target.messages.release_reserved(self.bytes);
            return;
        }
        target.messages.commit_reserved(message, self.bytes);
        if let Some(wake) = &target.wake {
            wake();
        }
    }
}

impl Drop for GroupMessageReservation {
    fn drop(&mut self) {
        if !self.committed {
            let mut state = self.group.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(target) = state.ports.get_mut(&self.peer) {
                target.messages.release_reserved(self.bytes);
            }
        }
    }
}
/// Failure to post a message to a port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PostError {
    /// The payload failed structured-clone validation.
    Invalid,
    /// The source port, its peer, or the destination port is closed.
    Closed,
    /// The destination queue is full.
    Queue(QueueError),
}

/// Per-port synchronization state.
#[derive(Default)]
pub struct PortState {
    /// Queued inbound messages.
    pub messages: MessageQueue,
    /// Whether this endpoint is closed.
    pub closed: bool,
    /// Paired endpoint identifier.
    pub peer_id: Option<u64>,
    /// Optional cross-thread wakeup for future worker execution.
    pub wake: Option<Box<dyn Fn() + Send + Sync>>,
}

#[derive(Default)]
struct State {
    ports: HashMap<u64, PortState>,
    next_port: u64,
    channels: HashMap<String, Vec<u64>>,
    environment: HashMap<String, WorkerValue>,
    env_bytes: usize,
    /// Broadcast subscription id -> owning isolate token (NWT-14).
    /// Token 0 is the unowned Rust-API default.
    sub_owners: HashMap<u64, u64>,
    /// Aggregate bytes of distinct broadcast channel names in the tree.
    broadcast_name_bytes: usize,
}

/// Isolate-group-local shared state for message ports, broadcasts and environment data.
#[derive(Default)]
pub struct WorkerGroupState(Mutex<State>);

impl WorkerGroupState {
    /// Create an isolated group state; no process-global state is shared.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Allocate and pair two message port endpoints.
    pub fn create_message_channel(&self) -> (u64, u64) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.next_port = state.next_port.wrapping_add(1).max(1);
        let first = state.next_port;
        state.next_port = state.next_port.wrapping_add(1).max(1);
        let second = state.next_port;
        state.ports.insert(
            first,
            PortState {
                peer_id: Some(second),
                ..PortState::default()
            },
        );
        state.ports.insert(
            second,
            PortState {
                peer_id: Some(first),
                ..PortState::default()
            },
        );
        (first, second)
    }

    /// Reserves queue capacity on the peer of `port_id` before committing or
    /// detaching caller-owned transfer handles.
    pub fn reserve_message(
        self: &Arc<Self>,
        port_id: u64,
        value: &WorkerValue,
        transferred_ports: &[u64],
    ) -> Result<GroupMessageReservation, PostError> {
        if value.validate().is_err() {
            return Err(PostError::Invalid);
        }
        let bytes = value
            .checked_encoded_len()
            .map_err(|_| PostError::Invalid)?
            .saturating_add(
                transferred_ports
                    .len()
                    .saturating_mul(std::mem::size_of::<u64>()),
            );
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(peer) = state
            .ports
            .get(&port_id)
            .and_then(|p| (!p.closed).then_some(p.peer_id).flatten())
        else {
            return Err(PostError::Closed);
        };
        let Some(target) = state.ports.get_mut(&peer) else {
            return Err(PostError::Closed);
        };
        if target.closed {
            return Err(PostError::Closed);
        }
        target
            .messages
            .try_reserve_bytes(bytes)
            .map_err(PostError::Queue)?;
        Ok(GroupMessageReservation {
            group: Arc::clone(self),
            peer,
            bytes,
            committed: false,
        })
    }

    /// Reserve queue capacity with a caller-computed byte count.
    ///
    /// NWT-06: values produced by a local encoder have already been
    /// validated and measured during encoding, so [`Self::reserve_message`]'s
    /// validate + measure re-walks are skipped here. The caller must pass
    /// the same accounting [`WorkerValue::encoded_len`] would produce.
    pub fn reserve_message_sized(
        self: &Arc<Self>,
        port_id: u64,
        bytes: usize,
        transferred_ports: &[u64],
    ) -> Result<GroupMessageReservation, PostError> {
        let bytes = bytes.saturating_add(
            transferred_ports
                .len()
                .saturating_mul(std::mem::size_of::<u64>()),
        );
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(peer) = state
            .ports
            .get(&port_id)
            .and_then(|p| (!p.closed).then_some(p.peer_id).flatten())
        else {
            return Err(PostError::Closed);
        };
        let Some(target) = state.ports.get_mut(&peer) else {
            return Err(PostError::Closed);
        };
        if target.closed {
            return Err(PostError::Closed);
        }
        target
            .messages
            .try_reserve_bytes(bytes)
            .map_err(PostError::Queue)?;
        Ok(GroupMessageReservation {
            group: Arc::clone(self),
            peer,
            bytes,
            committed: false,
        })
    }

    /// Number of messages currently queued on a port (0 when absent).
    pub fn queued_message_count(&self, port_id: u64) -> usize {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ports
            .get(&port_id)
            .map(|port| port.messages.len())
            .unwrap_or(0)
    }

    /// Install (or replace) the wakeup callback for one port endpoint.
    pub fn set_port_wake(&self, port_id: u64, wake: Box<dyn Fn() + Send + Sync>) -> bool {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match state.ports.get_mut(&port_id) {
            Some(port) => {
                port.wake = Some(wake);
                true
            }
            None => false,
        }
    }

    /// Whether a broadcast subscriber id is still registered on `name`.
    pub fn has_broadcast_subscriber(&self, name: &str, id: u64) -> bool {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state
            .channels
            .get(name)
            .is_some_and(|ids| ids.contains(&id))
    }

    /// Queue a message for the peer of `port_id`.
    ///
    /// Fails closed when the payload is not cloneable, either endpoint is
    /// closed, or the destination queue reached its message or byte bound.
    pub fn post_message(&self, port_id: u64, message: PortMessage) -> Result<(), PostError> {
        if message.value.validate().is_err() {
            return Err(PostError::Invalid);
        }
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(peer) = state
            .ports
            .get(&port_id)
            .and_then(|p| (!p.closed).then_some(p.peer_id).flatten())
        else {
            return Err(PostError::Closed);
        };
        let Some(target) = state.ports.get_mut(&peer) else {
            return Err(PostError::Closed);
        };
        if target.closed {
            return Err(PostError::Closed);
        }
        target.messages.push(message).map_err(|err| match err {
            QueueError::Invalid => PostError::Invalid,
            other => PostError::Queue(other),
        })?;
        if let Some(wake) = &target.wake {
            wake();
        }
        Ok(())
    }

    /// Synchronously dequeue one message from a port.
    pub fn receive_message_on_port(&self, port_id: u64) -> Option<PortMessage> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ports
            .get_mut(&port_id)?
            .messages
            .pop_front()
    }

    /// Close a port and its peer; queued inbound messages remain drainable.
    pub fn close_port(&self, port_id: u64) -> bool {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(peer) = state.ports.get(&port_id).and_then(|p| p.peer_id) else {
            return false;
        };
        let mut changed = false;
        if let Some(port) = state.ports.get_mut(&port_id) {
            changed |= !port.closed;
            port.closed = true;
        }
        if let Some(port) = state.ports.get_mut(&peer) {
            changed |= !port.closed;
            port.closed = true;
        }
        changed
    }

    /// Move an endpoint identity out of this group’s ownership table.
    pub fn take_port(&self, port_id: u64) -> Option<PortState> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ports
            .remove(&port_id)
    }

    /// Remove an endpoint and discard every message it still holds.
    ///
    /// Used to reclaim closed or failed endpoints without retaining their
    /// unread payloads. The peer is left untouched so a surviving handle can
    /// still drain it.
    pub fn discard_port(&self, port_id: u64) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ports
            .remove(&port_id)
            .is_some()
    }

    /// Close and remove both endpoints of a paired channel.
    ///
    /// This discards any unread messages on either side. It is used for
    /// rollback after a failed spawn and for final teardown once neither side
    /// can be observed.
    pub fn discard_channel(&self, first: u64, second: u64) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.ports.remove(&first);
        state.ports.remove(&second);
    }

    /// Register a broadcast subscriber and return its identity.
    ///
    /// Returns `Err(BroadcastError::SubscriberLimit)` once
    /// [`MAX_BROADCAST_SUBSCRIBERS`] (256) subscribers are registered on `name`.
    /// Call [`Self::broadcast_close`] to unsubscribe and release admission
    /// headroom.
    pub fn subscribe(&self, name: impl Into<String>) -> Result<u64, BroadcastError> {
        self.subscribe_owned(name, 0)
    }

    /// Register a broadcast subscriber owned by isolate `owner` (NWT-14).
    pub fn subscribe_owned(
        &self,
        name: impl Into<String>,
        owner: u64,
    ) -> Result<u64, BroadcastError> {
        let name = name.into();
        if name.len() > MAX_BROADCAST_NAME_BYTES {
            return Err(BroadcastError::SubscriberLimit);
        }
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state
            .channels
            .get(&name)
            .is_some_and(|ids| ids.len() >= MAX_BROADCAST_SUBSCRIBERS)
        {
            return Err(BroadcastError::SubscriberLimit);
        }
        // Tree-wide admission caps: distinct names, aggregate name bytes,
        // and total subscribers across the whole worker tree.
        let is_new_name = !state.channels.contains_key(&name);
        let total_subscribers: usize = state.channels.values().map(Vec::len).sum();
        if total_subscribers >= MAX_BROADCAST_TOTAL_SUBSCRIBERS
            || (is_new_name
                && (state.channels.len() >= MAX_BROADCAST_CHANNEL_NAMES
                    || state.broadcast_name_bytes.saturating_add(name.len())
                        > MAX_BROADCAST_NAME_BYTES_TOTAL))
        {
            return Err(BroadcastError::SubscriberLimit);
        }
        if is_new_name {
            state.broadcast_name_bytes = state.broadcast_name_bytes.saturating_add(name.len());
        }
        state.next_port = state.next_port.wrapping_add(1).max(1);
        let id = state.next_port;
        state.ports.insert(id, PortState::default());
        if owner != 0 {
            state.sub_owners.insert(id, owner);
        }
        state.channels.entry(name).or_default().push(id);
        Ok(id)
    }

    /// Whether any subscriber on `name` belongs to a different isolate
    /// than `owner` (NWT-14 fast path for isolate-local broadcasts).
    pub fn has_broadcast_remote(&self, name: &str, owner: u64) -> bool {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.channels.get(name).is_some_and(|ids| {
            ids.iter()
                .any(|id| state.sub_owners.get(id).copied().unwrap_or(0) != owner)
        })
    }

    /// Publish a message to up to [`MAX_BROADCAST_SUBSCRIBERS`] subscribers
    /// except the sender.
    ///
    /// Reserves target queue slots under the lock, clones payloads outside the
    /// group mutex, and then commits deliveries.
    pub fn broadcast_post(&self, name: &str, sender: u64, value: WorkerValue) -> usize {
        self.broadcast_post_inner(name, sender, None, value)
    }

    /// Publish a message only to subscribers owned by a different isolate
    /// than `sender_owner` (native same-isolate filtering; the JS layer
    /// delivers to same-isolate channels itself).
    pub fn broadcast_post_owned(
        &self,
        name: &str,
        sender: u64,
        sender_owner: u64,
        value: WorkerValue,
    ) -> usize {
        self.broadcast_post_inner(name, sender, Some(sender_owner), value)
    }

    fn broadcast_post_inner(
        &self,
        name: &str,
        sender: u64,
        sender_owner: Option<u64>,
        value: WorkerValue,
    ) -> usize {
        if value.validate().is_err() {
            return 0;
        }
        let Ok(msg_bytes) = value.checked_encoded_len() else {
            return 0;
        };
        let reserved_ids: Vec<u64> = {
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            // Tree-wide queued broadcast bytes already outstanding on this
            // channel's subscriber queues; never reserve past the cap.
            // R3 H3: include in-flight reservations (`accounted_bytes`)
            // so concurrent worker threads cannot overshoot the cap.
            let mut queued_bytes: usize = state
                .channels
                .values()
                .flatten()
                .filter_map(|id| state.ports.get(id))
                .map(|port| port.messages.accounted_bytes())
                .sum();
            let candidates: Vec<u64> = state
                .channels
                .get(name)
                .map(|ids| {
                    ids.iter()
                        .copied()
                        .filter(|id| *id != sender)
                        .filter(|id| {
                            sender_owner.is_none_or(|owner| {
                                state.sub_owners.get(id).copied().unwrap_or(0) != owner
                            })
                        })
                        .take(MAX_BROADCAST_SUBSCRIBERS)
                        .collect()
                })
                .unwrap_or_default();
            let mut reserved = Vec::with_capacity(candidates.len());
            for id in candidates {
                if queued_bytes.saturating_add(msg_bytes) > MAX_BROADCAST_QUEUED_BYTES {
                    break;
                }
                if let Some(port) = state.ports.get_mut(&id)
                    && !port.closed
                    && port.messages.try_reserve_bytes(msg_bytes).is_ok()
                {
                    queued_bytes = queued_bytes.saturating_add(msg_bytes);
                    reserved.push(id);
                }
            }
            reserved
        };
        if reserved_ids.is_empty() {
            return 0;
        }
        struct BroadcastReserveGuard<'a> {
            mutex: &'a Mutex<State>,
            ids: Vec<u64>,
            bytes: usize,
            armed: bool,
        }
        impl Drop for BroadcastReserveGuard<'_> {
            fn drop(&mut self) {
                if !self.armed {
                    return;
                }
                let mut state = self.mutex.lock().unwrap_or_else(|e| e.into_inner());
                for id in &self.ids {
                    if let Some(port) = state.ports.get_mut(id) {
                        port.messages.release_reserved(self.bytes);
                    }
                }
            }
        }
        let mut guard = BroadcastReserveGuard {
            mutex: &self.0,
            ids: reserved_ids,
            bytes: msg_bytes,
            armed: true,
        };
        let mut cloned = Vec::with_capacity(guard.ids.len());
        for &id in &guard.ids {
            cloned.push((
                id,
                PortMessage {
                    value: value.clone(),
                    transferred_ports: Vec::new(),
                },
            ));
        }
        guard.armed = false;
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut delivered = 0;
        for (id, message) in cloned {
            if let Some(port) = state.ports.get_mut(&id) {
                if !port.closed {
                    port.messages.commit_reserved(message, msg_bytes);
                    delivered += 1;
                    if let Some(wake) = &port.wake {
                        wake();
                    }
                } else {
                    port.messages.release_reserved(msg_bytes);
                }
            }
        }
        delivered
    }

    /// Unsubscribe and close a broadcast endpoint.
    pub fn broadcast_close(&self, name: &str, id: u64) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ids) = state.channels.get_mut(name) {
            ids.retain(|item| *item != id);
        }
        if state.channels.get(name).is_some_and(Vec::is_empty) {
            state.channels.remove(name);
            state.broadcast_name_bytes = state.broadcast_name_bytes.saturating_sub(name.len());
        }
        state.sub_owners.remove(&id);
        state.ports.remove(&id);
    }

    /// Remove every broadcast subscription owned by `owner` (worker-exit
    /// cleanup). Returns how many subscriptions were reclaimed.
    pub fn remove_broadcasts_for_owner(&self, owner: u64) -> usize {
        if owner == 0 {
            return 0;
        }
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let stale: Vec<u64> = state
            .sub_owners
            .iter()
            .filter(|(_, token)| **token == owner)
            .map(|(id, _)| *id)
            .collect();
        let removed = stale.len();
        for id in stale {
            state.sub_owners.remove(&id);
            state.ports.remove(&id);
            for (name, ids) in state.channels.iter_mut() {
                ids.retain(|item| *item != id);
                let _ = name;
            }
        }
        let empty: Vec<String> = state
            .channels
            .iter()
            .filter(|(_, ids)| ids.is_empty())
            .map(|(name, _)| name.clone())
            .collect();
        for name in empty {
            state.channels.remove(&name);
            state.broadcast_name_bytes = state.broadcast_name_bytes.saturating_sub(name.len());
        }
        removed
    }

    /// Set an environment-data entry; `None` removes it.
    pub fn set_environment_data(&self, key: String, value: Option<WorkerValue>) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(value) = value {
            if value.validate().is_err() {
                return;
            }
            let new_bytes = key.len().saturating_add(value.encoded_len());
            let old_bytes = state
                .environment
                .get(&key)
                .map(|old| key.len().saturating_add(old.encoded_len()))
                .unwrap_or(0);
            let total = state
                .env_bytes
                .saturating_sub(old_bytes)
                .saturating_add(new_bytes);
            if (!state.environment.contains_key(&key)
                && state.environment.len() >= MAX_ENV_DATA_ENTRIES)
                || total > MAX_ENV_DATA_BYTES
            {
                return;
            }
            state.env_bytes = total;
            state.environment.insert(key, value);
        } else {
            if let Some(old) = state.environment.remove(&key) {
                state.env_bytes = state
                    .env_bytes
                    .saturating_sub(key.len().saturating_add(old.encoded_len()));
            }
        }
    }

    /// Get a cloned environment-data value.
    pub fn get_environment_data(&self, key: &str) -> Option<WorkerValue> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .environment
            .get(key)
            .cloned()
    }

    /// Clone the current environment-data map for a newly-created worker.
    pub fn clone_snapshot(&self) -> HashMap<String, WorkerValue> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .environment
            .clone()
    }
}

/// A cooperative termination flag shared by a worker thread and its parent.
#[derive(Clone, Debug, Default)]
pub struct TerminationToken(Arc<AtomicBool>);

impl TerminationToken {
    /// Create an unset token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Request termination.
    pub fn terminate(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }

    /// True once termination was requested.
    pub fn is_terminated(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// Returns the shared flag so an engine interrupt handler can observe it
    /// without going through this wrapper.
    pub fn shared_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0)
    }
}

/// A shared budget for the number of concurrently live workers in one tree.
///
/// Cloning shares the same counter, so every descendant of a runtime
/// contributes to one [`MAX_ACTIVE_WORKERS`] limit. The root budget must be
/// cloned into each worker context and passed to nested spawns.
#[derive(Clone, Debug, Default)]
pub struct WorkerBudget {
    active: Arc<AtomicUsize>,
}

impl WorkerBudget {
    /// Create a root budget with no active workers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of workers currently holding a slot.
    pub fn active_workers(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }

    fn acquire(&self) -> Result<(), WorkerSpawnError> {
        let mut current = self.active.load(Ordering::Acquire);
        loop {
            if current >= MAX_ACTIVE_WORKERS {
                return Err(WorkerSpawnError::LimitReached);
            }
            match self.active.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(()),
                Err(observed) => current = observed,
            }
        }
    }

    /// Reserve one active-worker slot without starting a thread.
    ///
    /// The returned [`WorkerReservation`] releases the slot when dropped. Use
    /// it to reserve before creating any port endpoints, then pass it to
    /// [`Self::spawn_reserved`] so the permit lives until the worker thread
    /// exits rather than until the parent drops its handle.
    pub fn reserve(&self) -> Result<WorkerReservation, WorkerSpawnError> {
        self.acquire()?;
        Ok(WorkerReservation {
            budget: self.clone(),
            released: false,
        })
    }

    fn release(&self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }

    /// Spawn one worker thread against this budget.
    ///
    /// `depth` is the new worker's depth: a direct child of the main thread is
    /// `1`, and [`MAX_WORKER_DEPTH`] is the deepest permitted worker. The
    /// returned [`WorkerSlot`] joins the thread on drop; the active-worker
    /// permit is released when the thread entry returns, independently of the
    /// handle.
    pub fn spawn<F>(&self, depth: u32, run: F) -> Result<WorkerSlot, WorkerSpawnError>
    where
        F: FnOnce(WorkerContext) + Send + 'static,
    {
        let reservation = self.reserve()?;
        self.spawn_reserved(reservation, depth, run)
    }

    /// Spawn one worker thread using an already-reserved slot.
    ///
    /// On any failure the reservation is dropped and its slot released. The
    /// reservation is moved into the thread entry, so a worker stopped from
    /// inside still returns its permit.
    pub fn spawn_reserved<F>(
        &self,
        reservation: WorkerReservation,
        depth: u32,
        run: F,
    ) -> Result<WorkerSlot, WorkerSpawnError>
    where
        F: FnOnce(WorkerContext) + Send + 'static,
    {
        self.spawn_reserved_with_token(reservation, depth, TerminationToken::new(), run)
    }

    /// Spawn one worker thread using an already-reserved slot and caller-supplied
    /// [`TerminationToken`] so pre-launch handles can share the exact same wake
    /// state before the thread begins running.
    pub fn spawn_reserved_with_token<F>(
        &self,
        reservation: WorkerReservation,
        depth: u32,
        termination: TerminationToken,
        run: F,
    ) -> Result<WorkerSlot, WorkerSpawnError>
    where
        F: FnOnce(WorkerContext) + Send + 'static,
    {
        if !Arc::ptr_eq(&reservation.budget.active, &self.active) {
            return Err(WorkerSpawnError::ForeignReservation);
        }
        if depth == 0 || depth > MAX_WORKER_DEPTH {
            return Err(WorkerSpawnError::DepthExceeded);
        }
        let thread_id = next_worker_thread_id();
        let context = WorkerContext {
            thread_id,
            depth,
            budget: self.clone(),
            termination: termination.clone(),
        };
        let handle = match thread::Builder::new()
            .name(format!("vael-worker-{thread_id}"))
            .spawn(move || {
                // The permit belongs to the thread, not the parent handle.
                let _reservation = reservation;
                run(context);
            }) {
            Ok(handle) => handle,
            Err(_) => return Err(WorkerSpawnError::ThreadSpawn),
        };
        Ok(WorkerSlot {
            termination,
            thread_id,
            handle: Some(handle),
        })
    }
}

/// One reserved active-worker slot.
///
/// Dropping the reservation releases the slot; a running worker holds it until
/// its thread entry returns.
#[derive(Debug)]
pub struct WorkerReservation {
    budget: WorkerBudget,
    released: bool,
}

impl WorkerReservation {
    fn release(&mut self) {
        if !self.released {
            self.released = true;
            self.budget.release();
        }
    }
}

impl Drop for WorkerReservation {
    fn drop(&mut self) {
        self.release();
    }
}

/// The state handed to a worker thread entrypoint.
pub struct WorkerContext {
    /// Process-unique worker thread identifier.
    pub thread_id: u64,
    /// Worker nesting depth, from `1` to [`MAX_WORKER_DEPTH`].
    pub depth: u32,
    /// The shared tree budget, for nested spawns.
    pub budget: WorkerBudget,
    /// Cooperative termination flag.
    pub termination: TerminationToken,
}

/// Failure to reserve or start a worker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerSpawnError {
    /// The tree already holds [`MAX_ACTIVE_WORKERS`] live workers.
    LimitReached,
    /// `depth` was `0` or greater than [`MAX_WORKER_DEPTH`].
    DepthExceeded,
    /// The OS refused to start the thread.
    ThreadSpawn,
    /// The reservation belongs to a different worker budget.
    ForeignReservation,
}

/// A joined worker thread panicked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkerJoinError;

/// An owned worker slot.
///
/// Dropping the slot requests termination and joins the thread, so a worker
/// never outlives its tree. Call [`Self::shutdown`] explicitly to surface a
/// panic.
#[derive(Debug)]
pub struct WorkerSlot {
    termination: TerminationToken,
    thread_id: u64,
    handle: Option<JoinHandle<()>>,
}

impl WorkerSlot {
    /// Process-unique worker thread identifier.
    pub fn thread_id(&self) -> u64 {
        self.thread_id
    }

    /// The shared termination flag.
    pub fn termination(&self) -> TerminationToken {
        self.termination.clone()
    }

    /// Request termination. Returns `true` only for the first request.
    pub fn terminate(&self) -> bool {
        self.termination.terminate()
    }

    /// True once the worker thread has exited.
    pub fn is_finished(&self) -> bool {
        self.handle
            .as_ref()
            .is_none_or(std::thread::JoinHandle::is_finished)
    }

    /// Wait for the thread without requesting termination.
    pub fn join(&mut self) -> Result<(), WorkerJoinError> {
        let Some(handle) = self.handle.take() else {
            return Ok(());
        };
        handle.join().map_err(|_| WorkerJoinError)
    }

    /// Request termination, then wait for the thread.
    pub fn shutdown(&mut self) -> Result<(), WorkerJoinError> {
        self.termination.terminate();
        self.join()
    }
}

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        self.termination.terminate();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// An event emitted by a worker thread toward its parent.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkerEvent {
    /// The worker runtime started and can receive messages.
    Online {
        /// Emitting worker.
        thread_id: u64,
    },
    /// A structured-clone message arrived.
    Message {
        /// Emitting worker.
        thread_id: u64,
        /// Cloned payload.
        value: WorkerValue,
    },
    /// The worker raised an uncaught error.
    Error {
        /// Emitting worker.
        thread_id: u64,
        /// Error class name.
        name: String,
        /// Error message.
        message: String,
        /// Optional stack trace.
        stack: Option<String>,
    },
    /// The worker exited, normally or after termination.
    Exit {
        /// Emitting worker.
        thread_id: u64,
        /// Exit code.
        code: i32,
    },
}

/// A command sent from a parent toward a worker thread.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkerCommand {
    /// Deliver a structured-clone message.
    Message(PortMessage),
    /// Change whether the worker keeps its parent alive.
    Ref(bool),
    /// Stop the worker and interrupt running JavaScript.
    Terminate,
}

/// Maximum accepted length of an `eval`, data-URL, or file-URL entry string.
pub const MAX_WORKER_ENTRY_BYTES: usize = 16 * 1024 * 1024;

/// Capabilities a parent may delegate to a worker.
///
/// The defaults deny every transport, including inline `eval`. A worker runtime
/// must be created with a policy no wider than its parent's; the parent's
/// options are copied into the worker at spawn time and never re-read from
/// ambient state.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WorkerEntryPolicy {
    /// Permit inline `eval` source.
    pub allow_eval: bool,
    /// Permit a local filesystem path.
    pub allow_file: bool,
    /// Permit a `file:` URL.
    pub allow_file_url: bool,
    /// Permit a `data:` URL.
    pub allow_data_url: bool,
    /// Permit an `https:` or `http:` URL.
    pub allow_remote: bool,
    /// Permit an `npm:` specifier.
    pub allow_npm: bool,
}

impl WorkerEntryPolicy {
    /// The most restrictive policy: every transport, including `eval`, is
    /// denied.
    pub fn deny_all() -> Self {
        Self::default()
    }

    /// A policy permitting inline source, local paths, and `file:` URLs,
    /// matching the default local-only runtime.
    pub fn local() -> Self {
        Self {
            allow_eval: true,
            allow_file: true,
            allow_file_url: true,
            ..Self::default()
        }
    }
}

/// One validated worker entrypoint.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkerEntry {
    /// Inline JavaScript passed through `eval`.
    Eval(String),
    /// Local filesystem path.
    File(String),
    /// Canonical `file:` URL.
    FileUrl(String),
    /// Canonical `data:` URL.
    DataUrl(String),
    /// `http:` or `https:` URL.
    Remote(String),
    /// `npm:` package specifier.
    Npm(String),
}

/// Worker entrypoint rejection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerEntryError {
    /// The entry was empty.
    Empty,
    /// The entry exceeded [`MAX_WORKER_ENTRY_BYTES`] or contained a NUL byte.
    Invalid,
    /// A `file:` URL did not parse.
    InvalidUrl,
    /// The entry's transport is disabled by the inherited policy.
    Forbidden,
    /// The specifier uses a scheme this runtime does not implement.
    UnsupportedScheme,
}

/// Classify a worker entrypoint against the inherited capability policy.
///
/// `eval` is an explicit boolean rather than a string prefix so callers cannot
/// smuggle a local path into `eval: true`; the inline source is returned only
/// for [`WorkerEntry::Eval`]. A relative or absolute path, `file:` URL, `data:`
/// URL, remote URL, and `npm:` specifier each require their matching policy
/// flag. Any other `scheme:` fails closed.
pub fn resolve_worker_entry(
    spec: &str,
    eval: bool,
    policy: WorkerEntryPolicy,
) -> Result<WorkerEntry, WorkerEntryError> {
    if spec.is_empty() {
        return Err(WorkerEntryError::Empty);
    }
    if spec.len() > MAX_WORKER_ENTRY_BYTES || spec.as_bytes().contains(&0) {
        return Err(WorkerEntryError::Invalid);
    }
    if eval {
        return if policy.allow_eval {
            Ok(WorkerEntry::Eval(spec.to_owned()))
        } else {
            Err(WorkerEntryError::Forbidden)
        };
    }
    if spec.starts_with("file:") {
        if !policy.allow_file_url {
            return Err(WorkerEntryError::Forbidden);
        }
        let url = url::Url::parse(spec).map_err(|_| WorkerEntryError::InvalidUrl)?;
        if url.scheme() != "file" {
            return Err(WorkerEntryError::InvalidUrl);
        }
        return Ok(WorkerEntry::FileUrl(url.to_string()));
    }
    if spec.starts_with("data:") {
        return if policy.allow_data_url {
            Ok(WorkerEntry::DataUrl(spec.to_owned()))
        } else {
            Err(WorkerEntryError::Forbidden)
        };
    }
    if let Some(rest) = spec
        .strip_prefix("https://")
        .or_else(|| spec.strip_prefix("http://"))
    {
        if rest.is_empty() {
            return Err(WorkerEntryError::InvalidUrl);
        }
        return if policy.allow_remote {
            Ok(WorkerEntry::Remote(spec.to_owned()))
        } else {
            Err(WorkerEntryError::Forbidden)
        };
    }
    if spec.starts_with("npm:") || spec.starts_with("npm://") {
        return if policy.allow_npm {
            Ok(WorkerEntry::Npm(spec.to_owned()))
        } else {
            Err(WorkerEntryError::Forbidden)
        };
    }
    if spec.contains("://") || spec.starts_with("jsr:") || spec.starts_with("github:") {
        return Err(WorkerEntryError::UnsupportedScheme);
    }
    if policy.allow_file {
        Ok(WorkerEntry::File(spec.to_owned()))
    } else {
        Err(WorkerEntryError::Forbidden)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_ports_deliver_and_close() {
        let group = WorkerGroupState::new();
        let (a, b) = group.create_message_channel();
        assert_eq!(
            group.post_message(
                a,
                PortMessage {
                    value: WorkerValue::String("ok".into()),
                    transferred_ports: vec![]
                }
            ),
            Ok(())
        );
        assert_eq!(
            group.receive_message_on_port(b).unwrap().value,
            WorkerValue::String("ok".into())
        );
        assert!(group.close_port(a));
        assert_eq!(
            group.post_message(
                a,
                PortMessage {
                    value: WorkerValue::Null,
                    transferred_ports: vec![]
                }
            ),
            Err(PostError::Closed)
        );
    }

    #[test]
    fn broadcast_and_environment_are_group_local() {
        let group = WorkerGroupState::new();
        let a = group.subscribe("topic").unwrap();
        let b = group.subscribe("topic").unwrap();
        assert_eq!(group.broadcast_post("topic", a, WorkerValue::Bool(true)), 1);
        assert_eq!(
            group.receive_message_on_port(b).unwrap().value,
            WorkerValue::Bool(true)
        );
        group.set_environment_data("key".into(), Some(WorkerValue::Number(4.0)));
        assert_eq!(
            group.clone_snapshot().get("key"),
            Some(&WorkerValue::Number(4.0))
        );
        assert_eq!(WorkerGroupState::new().get_environment_data("key"), None);
    }

    #[test]
    fn clone_caps_are_enforced() {
        assert_eq!(
            WorkerValue::ArrayBuffer(vec![0; MAX_WORKER_VALUE_BYTES + 1]).validate(),
            Err(CloneLimitError::Bytes)
        );
        let mut deep = WorkerValue::Null;
        for _ in 0..MAX_WORKER_VALUE_DEPTH + 1 {
            deep = WorkerValue::Array(vec![deep]);
        }
        assert_eq!(deep.validate(), Err(CloneLimitError::Depth));
        assert_eq!(
            WorkerValue::Array(vec![WorkerValue::Null; MAX_WORKER_VALUE_NODES]).validate(),
            Err(CloneLimitError::Nodes)
        );
        assert_eq!(
            WorkerValue::Node(0).validate(),
            Err(CloneLimitError::Reference)
        );
    }

    #[test]
    fn graph_represents_cycles_and_rejects_dangling_refs() {
        // nodes[0] = { self: nodes[0] }
        let cyclic = WorkerGraph::new(
            vec![WorkerValue::Object(vec![(
                "self".into(),
                WorkerValue::Node(0),
            )])],
            0,
        );
        assert_eq!(cyclic.validate(), Ok(()));

        let dangling = WorkerGraph::new(vec![WorkerValue::Node(9)], 0);
        assert_eq!(dangling.validate(), Err(CloneLimitError::Reference));

        let deep = WorkerGraph::new(
            (0..MAX_WORKER_VALUE_DEPTH + 1)
                .map(|id| WorkerValue::Node(id as u64 + 1))
                .chain(std::iter::once(WorkerValue::Null))
                .collect(),
            0,
        );
        assert_eq!(deep.validate(), Err(CloneLimitError::Depth));
    }

    #[test]
    fn queues_enforce_message_and_byte_bounds() {
        let mut queue = MessageQueue::new();
        assert_eq!(
            queue.push(PortMessage {
                value: WorkerValue::Node(0),
                transferred_ports: vec![],
            }),
            Err(QueueError::Invalid)
        );
        for _ in 0..MAX_QUEUED_MESSAGES {
            queue
                .push(PortMessage {
                    value: WorkerValue::Null,
                    transferred_ports: vec![],
                })
                .unwrap();
        }
        assert_eq!(
            queue.push(PortMessage {
                value: WorkerValue::Null,
                transferred_ports: vec![],
            }),
            Err(QueueError::Messages)
        );
        assert_eq!(queue.len(), MAX_QUEUED_MESSAGES);
        while queue.pop_front().is_some() {}
        assert!(queue.is_empty());
        assert_eq!(queue.bytes(), 0);

        let chunk = WorkerValue::ArrayBuffer(vec![0; MAX_QUEUED_BYTES / 2 + 1]);
        let mut bytes = MessageQueue::new();
        bytes
            .push(PortMessage {
                value: chunk.clone(),
                transferred_ports: vec![],
            })
            .unwrap();
        assert_eq!(
            bytes.push(PortMessage {
                value: chunk,
                transferred_ports: vec![],
            }),
            Err(QueueError::Bytes)
        );
    }

    #[test]
    fn budget_enforces_depth_and_shared_active_limit() {
        let budget = WorkerBudget::new();
        assert_eq!(
            budget.spawn(0, |_| {}).unwrap_err(),
            WorkerSpawnError::DepthExceeded
        );
        assert_eq!(
            budget.spawn(MAX_WORKER_DEPTH + 1, |_| {}).unwrap_err(),
            WorkerSpawnError::DepthExceeded
        );

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let mut slots = Vec::new();
        for _ in 0..MAX_ACTIVE_WORKERS {
            let tx = started_tx.clone();
            slots.push(
                budget
                    .spawn(1, move |ctx| {
                        tx.send(()).unwrap();
                        while !ctx.termination.is_terminated() {
                            std::thread::yield_now();
                        }
                    })
                    .unwrap(),
            );
        }
        for _ in 0..MAX_ACTIVE_WORKERS {
            started_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
        }
        assert_eq!(budget.active_workers(), MAX_ACTIVE_WORKERS);
        assert_eq!(
            budget.spawn(1, |_| {}).unwrap_err(),
            WorkerSpawnError::LimitReached
        );
        for slot in &mut slots {
            slot.shutdown().unwrap();
        }
        assert_eq!(budget.active_workers(), 0);
    }

    #[test]
    fn dropping_a_slot_releases_the_budget() {
        let budget = WorkerBudget::new();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let mut slot = budget
            .spawn(1, move |_| {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
            .unwrap();
        started_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(budget.active_workers(), 1);
        release_tx.send(()).unwrap();
        slot.join().unwrap();
        assert_eq!(budget.active_workers(), 0);
        assert!(slot.thread_id() > MAIN_THREAD_ID);
    }

    #[test]
    fn foreign_reservations_are_rejected() {
        let owner = WorkerBudget::new();
        let other = WorkerBudget::new();
        let reservation = owner.reserve().unwrap();
        assert_eq!(
            other.spawn_reserved(reservation, 1, |_| {}).unwrap_err(),
            WorkerSpawnError::ForeignReservation
        );
        assert_eq!(owner.active_workers(), 0);
        assert_eq!(other.active_workers(), 0);
    }

    #[test]
    fn broadcast_close_removes_subscriber_records_and_empty_channels() {
        let group = WorkerGroupState::new();
        let id = group.subscribe("ephemeral").unwrap();
        group.broadcast_close("ephemeral", id);
        let state = group.0.lock().unwrap();
        assert!(!state.ports.contains_key(&id));
        assert!(!state.channels.contains_key("ephemeral"));
    }

    #[test]
    fn environment_data_is_bounded() {
        let group = WorkerGroupState::new();
        for index in 0..MAX_ENV_DATA_ENTRIES {
            group.set_environment_data(index.to_string(), Some(WorkerValue::Null));
        }
        group.set_environment_data("overflow".into(), Some(WorkerValue::Null));
        assert_eq!(group.clone_snapshot().len(), MAX_ENV_DATA_ENTRIES);
    }

    #[test]
    fn worker_entry_policy_classifies_and_denies_by_transport() {
        let local = WorkerEntryPolicy::local();
        assert_eq!(
            resolve_worker_entry("./worker.js", false, local),
            Ok(WorkerEntry::File("./worker.js".into()))
        );
        assert_eq!(
            resolve_worker_entry("file:///tmp/worker.js", false, local),
            Ok(WorkerEntry::FileUrl("file:///tmp/worker.js".into()))
        );
        assert_eq!(
            resolve_worker_entry("1 + 1", true, local),
            Ok(WorkerEntry::Eval("1 + 1".into()))
        );
        assert_eq!(
            resolve_worker_entry("1 + 1", true, WorkerEntryPolicy::deny_all()),
            Err(WorkerEntryError::Forbidden)
        );
        assert_eq!(
            resolve_worker_entry("data:text/javascript,1", false, local),
            Err(WorkerEntryError::Forbidden)
        );
        assert_eq!(
            resolve_worker_entry("https://example.test/worker.js", false, local),
            Err(WorkerEntryError::Forbidden)
        );
        assert_eq!(
            resolve_worker_entry("npm:worker", false, local),
            Err(WorkerEntryError::Forbidden)
        );
        let open = WorkerEntryPolicy {
            allow_data_url: true,
            allow_remote: true,
            allow_npm: true,
            ..local
        };
        assert_eq!(
            resolve_worker_entry("data:text/javascript,1", false, open),
            Ok(WorkerEntry::DataUrl("data:text/javascript,1".into()))
        );
        assert_eq!(
            resolve_worker_entry("https://example.test/worker.js", false, open),
            Ok(WorkerEntry::Remote("https://example.test/worker.js".into()))
        );
        assert_eq!(
            resolve_worker_entry("npm:worker", false, open),
            Ok(WorkerEntry::Npm("npm:worker".into()))
        );
        assert_eq!(
            resolve_worker_entry("jsr:@scope/pkg", false, open),
            Err(WorkerEntryError::UnsupportedScheme)
        );
        assert_eq!(
            resolve_worker_entry("", false, open),
            Err(WorkerEntryError::Empty)
        );
        assert_eq!(
            resolve_worker_entry("a\0b", false, open),
            Err(WorkerEntryError::Invalid)
        );
    }

    #[test]
    fn group_transport_carries_messages_across_os_threads() {
        let group = WorkerGroupState::new();
        let (worker_end, parent_end) = group.create_message_channel();
        let budget = WorkerBudget::new();
        let worker_group = group.clone();
        let mut slot = budget
            .spawn(1, move |_ctx| {
                worker_group
                    .post_message(
                        worker_end,
                        PortMessage {
                            value: WorkerValue::String("from-worker".into()),
                            transferred_ports: vec![],
                        },
                    )
                    .unwrap();
            })
            .unwrap();
        slot.join().unwrap();
        assert_eq!(
            group.receive_message_on_port(parent_end).unwrap().value,
            WorkerValue::String("from-worker".into())
        );
    }

    #[test]
    fn graph_validate_rejects_oversized_unreachable_and_nested_graphs() {
        let oversized = WorkerGraph::new(vec![WorkerValue::Null; MAX_WORKER_VALUE_NODES + 1], 0);
        assert_eq!(oversized.validate(), Err(CloneLimitError::Nodes));

        let unreachable = WorkerGraph::new(
            vec![WorkerValue::String("padding".into()), WorkerValue::Null],
            1,
        );
        assert_eq!(unreachable.validate(), Err(CloneLimitError::Reference));

        let empty = WorkerGraph::new(Vec::new(), 0);
        assert_eq!(empty.validate(), Err(CloneLimitError::Reference));

        let nested_unreachable = WorkerGraph::new(
            vec![WorkerValue::Graph(Box::new(WorkerGraph::new(
                vec![WorkerValue::Null, WorkerValue::Bool(true)],
                1,
            )))],
            0,
        );
        assert_eq!(
            nested_unreachable.validate(),
            Err(CloneLimitError::Reference)
        );

        let nested_over_budget = WorkerGraph::new(
            vec![
                WorkerValue::Array(vec![WorkerValue::Node(1), WorkerValue::Node(2)]),
                WorkerValue::Null,
                WorkerValue::Graph(Box::new(WorkerGraph::new(
                    vec![WorkerValue::Null; MAX_WORKER_VALUE_NODES - 1],
                    0,
                ))),
            ],
            0,
        );
        assert_eq!(nested_over_budget.validate(), Err(CloneLimitError::Nodes));
    }

    #[test]
    fn broadcast_post_caps_fan_out_and_skips_full_queues() {
        let group = WorkerGroupState::new();
        let sender = group.subscribe("capped").unwrap();
        let mut subscribers = Vec::new();
        for _ in 1..MAX_BROADCAST_SUBSCRIBERS {
            subscribers.push(group.subscribe("capped").unwrap());
        }
        assert_eq!(
            group.subscribe("capped"),
            Err(BroadcastError::SubscriberLimit),
            "257th subscriber must be rejected at admission"
        );
        // Fill the first subscriber's queue to capacity so broadcast_post skips it.
        for _ in 0..MAX_QUEUED_MESSAGES {
            assert_eq!(
                group.broadcast_post("capped", sender, WorkerValue::Null),
                MAX_BROADCAST_SUBSCRIBERS - 1
            );
        }
        // Every delivered slot hit capacity; additional posts must return 0 cleanly.
        assert_eq!(group.broadcast_post("capped", sender, WorkerValue::Null), 0);
        for id in subscribers {
            let mut count = 0usize;
            while group.receive_message_on_port(id).is_some() {
                count += 1;
            }
            assert_eq!(count, MAX_QUEUED_MESSAGES);
        }
        // Unsubscribing frees admission headroom again.
        group.broadcast_close("capped", sender);
        assert!(group.subscribe("capped").is_ok());
    }

    #[test]
    fn broadcast_owned_post_filters_same_owner_and_owner_sweep_reclaims() {
        // R2 M1/H3: native owner filtering + worker-exit sweep.
        let group = WorkerGroupState::new();
        let sender = group.subscribe_owned("topic", 7).unwrap();
        let same_isolate = group.subscribe_owned("topic", 7).unwrap();
        let other_isolate = group.subscribe_owned("topic", 9).unwrap();
        let delivered = group.broadcast_post_owned("topic", sender, 7, WorkerValue::Bool(true));
        assert_eq!(delivered, 1, "only the other isolate's subscriber receives");
        assert!(group.receive_message_on_port(same_isolate).is_none());
        assert!(group.receive_message_on_port(other_isolate).is_some());
        // Sweeping owner 9 reclaims its subscription and name budget.
        assert_eq!(group.remove_broadcasts_for_owner(9), 1);
        assert!(!group.has_broadcast_subscriber("topic", other_isolate));
        assert!(group.has_broadcast_subscriber("topic", same_isolate));
    }

    #[test]
    fn broadcast_subscribe_caps_distinct_names_and_name_bytes() {
        let group = WorkerGroupState::new();
        for index in 0..MAX_BROADCAST_CHANNEL_NAMES {
            group.subscribe_owned(format!("chan-{index}"), 1).unwrap();
        }
        assert_eq!(
            group.subscribe_owned("one-too-many", 1),
            Err(BroadcastError::SubscriberLimit)
        );
        // Aggregate name bytes: a single huge distinct name over the
        // remaining budget is rejected at admission.
        let group2 = WorkerGroupState::new();
        let huge = "n".repeat(MAX_BROADCAST_NAME_BYTES_TOTAL + 1);
        assert_eq!(
            group2.subscribe_owned(huge, 1),
            Err(BroadcastError::SubscriberLimit)
        );
    }

    #[test]
    fn graph_validate_rejects_bad_view_geometry() {
        // R2 L1: buffer_node must target an ArrayBuffer node and the
        // view geometry must fit it with element alignment.
        let bad_target = WorkerGraph::new(
            vec![
                WorkerValue::String("not-a-buffer".into()),
                WorkerValue::TypedArray {
                    kind: "Uint8Array".into(),
                    bytes: Vec::new(),
                    byte_offset: 0,
                    byte_length: 1,
                    buffer_node: Some(0),
                },
            ],
            1,
        );
        assert!(bad_target.validate().is_err());
        let out_of_bounds = WorkerGraph::new(
            vec![
                WorkerValue::ArrayBuffer(vec![0u8; 4]),
                WorkerValue::TypedArray {
                    kind: "Uint32Array".into(),
                    bytes: Vec::new(),
                    byte_offset: 2,
                    byte_length: 4,
                    buffer_node: Some(0),
                },
            ],
            1,
        );
        assert!(out_of_bounds.validate().is_err());
        let good = WorkerGraph::new(
            vec![
                WorkerValue::ArrayBuffer(vec![0u8; 8]),
                WorkerValue::TypedArray {
                    kind: "Uint32Array".into(),
                    bytes: Vec::new(),
                    byte_offset: 4,
                    byte_length: 4,
                    buffer_node: Some(0),
                },
            ],
            1,
        );
        assert!(good.validate().is_ok());
    }

    #[test]
    fn encoded_len_bounds_deeply_nested_values_without_stack_overflow() {
        let mut deep = WorkerValue::Null;
        for _ in 0..5_000 {
            deep = WorkerValue::Array(vec![deep]);
        }
        assert_eq!(deep.checked_encoded_len(), Err(CloneLimitError::Depth));
        assert!(deep.encoded_len() > MAX_WORKER_VALUE_BYTES);
        // Iterative drop so even huge test values clean up cleanly.
        let mut cur = Some(deep);
        while let Some(WorkerValue::Array(mut items)) = cur.take() {
            cur = items.pop();
        }
    }

    #[test]
    fn group_reservation_commit_after_peer_close_releases_budget_infallibly() {
        let group = WorkerGroupState::new();
        let (parent, worker) = group.create_message_channel();
        let payload = WorkerValue::String("x".repeat(MAX_QUEUED_BYTES / 2));
        let expected_bytes = payload.checked_encoded_len().unwrap();

        let reservation = group
            .reserve_message(parent, &payload, &[])
            .expect("initial reservation must succeed");
        {
            let state = group.0.lock().unwrap();
            let target = state.ports.get(&worker).unwrap();
            assert_eq!(target.messages.reserved_messages, 1);
            assert_eq!(target.messages.reserved_bytes, expected_bytes);
        }

        // Peer closes concurrently after reservation (and after JS buffer detach).
        assert!(group.close_port(worker));
        reservation.commit(PortMessage {
            value: payload,
            transferred_ports: Vec::new(),
        });

        {
            let mut state = group.0.lock().unwrap();
            let target = state.ports.get_mut(&worker).unwrap();
            assert_eq!(target.messages.reserved_messages, 0);
            assert_eq!(target.messages.reserved_bytes, 0);
            assert_eq!(target.messages.len(), 0);
            assert_eq!(target.messages.bytes(), 0);
            assert!(
                target.messages.try_reserve_bytes(MAX_QUEUED_BYTES).is_ok(),
                "full queue byte headroom must be restored after closed-peer commit"
            );
            target.messages.release_reserved(MAX_QUEUED_BYTES);
        }

        // Removing the peer altogether between reserve and commit is also an infallible no-op.
        let (p2, w2) = group.create_message_channel();
        let small = WorkerValue::Null;
        let res2 = group.reserve_message(p2, &small, &[]).unwrap();
        assert!(group.discard_port(w2));
        res2.commit(PortMessage {
            value: small,
            transferred_ports: Vec::new(),
        });
    }
}
