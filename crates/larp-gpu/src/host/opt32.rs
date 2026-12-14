//! Opt32/33: bounded, observational render graph for the short GPU sample.
//!
//! Recording threads supply the phase of each declared access. The submitted
//! lists provide the order, under Host::submit's existing serialization. This
//! order is not a GPU clock, a cross-queue fence, or permission to move work.
//! Never feed these samples to the synchronization or resource-lifetime code.
//!
//! Textures are whole instances, not subresources. An unordered access counts
//! as a possible write. Buffer refreshes are declared reads, even if the GPU
//! ends up reading only part of a view. Shader-selected bindless resources,
//! implicit copies, aliasing between objects and work outside the sampled
//! recording frames are not inferred. A missing edge proves nothing.

use crate::resource::HostTexture;
use crate::shadow::Shadow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};

const STRIDE: u64 = 8;
// Trade breadth for a complete sequence in fewer frames. Do not turn a
// truncated phase trace into a proof of independence, even within the frame.
fn stride() -> u64 { if crate::opt47::enabled(44) { 32 } else { STRIDE } }
const MAX_LIST: usize = 1024;
const MAX_FRAME: usize = 32768;
const MAX_SEGMENTS: usize = 96;
const MAX_EDGES: usize = 4096;
const TOP: usize = 48;

#[inline]
fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        crate::cardzones::sample::tag() == "Opt40"
            && std::env::var("LARP_OPT32_GRAPH").as_deref() == Ok("1")
    })
}

#[inline]
fn sampled_frame() -> Option<u64> {
    if !crate::cardzones::sample::active() || !enabled() {
        return None;
    }
    let frame = crate::frame::current();
    (frame % stride() == 0).then_some(frame)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Object {
    Texture(usize),
    Buffer { id: u64, start: usize, end: usize },
}

struct Event {
    object: Object,
    phase: u32,
    write: bool,
    // The weak ref prevents an allocator reusing the key while tracked,
    // without keeping the texture or its GPU allocation alive.
    texture: Option<Weak<HostTexture>>,
}

#[derive(Default)]
struct Recording {
    frame: u64,
    events: Vec<Event>,
    skipped: u64,
}

#[derive(Default)]
pub(super) struct Slot(OnceLock<Mutex<Recording>>);

impl Slot {
    #[inline]
    pub(super) fn texture(&self, copy: &Arc<HostTexture>, write: bool) {
        if let Some(frame) = sampled_frame() {
            self.note(
                frame,
                Object::Texture(Arc::as_ptr(copy) as usize),
                write,
                Some(copy),
            );
        }
    }

    #[inline]
    pub(super) fn buffer(&self, shadow: &Shadow, start: usize, length: usize, write: bool) {
        if let Some(frame) = sampled_frame()
            && length != 0
            && let Some(end) = start.checked_add(length)
        {
            self.note(
                frame,
                Object::Buffer {
                    id: shadow.id(),
                    start,
                    end,
                },
                write,
                None,
            );
        }
    }

    fn note(&self, frame: u64, object: Object, write: bool, texture: Option<&Arc<HostTexture>>) {
        let phase = crate::cardzones::phase_id();
        let mut r = self
            .0
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if r.frame != frame {
            let discarded = r.events.len() as u64;
            r.skipped += discarded;
            r.events.clear();
            r.frame = frame;
        }
        if r.events
            .last()
            .is_some_and(|v| v.object == object && v.write == write && v.phase == phase)
        {
            return;
        }
        if r.events.len() >= if crate::opt47::enabled(44) { 16 * MAX_LIST } else { MAX_LIST } {
            r.skipped += 1;
            return;
        }
        r.events.push(Event {
            object,
            phase,
            write,
            texture: texture.map(Arc::downgrade),
        });
    }

    pub(super) fn clear(&self) {
        if let Some(slot) = self.0.get() {
            let mut r = slot.lock().unwrap_or_else(|e| e.into_inner());
            r.skipped = 0;
            r.events.clear();
            if !crate::cardzones::sample::active() {
                r.events = Vec::new();
            }
        }
    }

    pub(super) fn submitted(&self, queue: usize) {
        if !crate::cardzones::sample::active() || queue >= 2 {
            return;
        }
        let Some(slot) = self.0.get() else { return };
        let mut r = slot.lock().unwrap_or_else(|e| e.into_inner());
        if r.events.is_empty() {
            return;
        }
        // Consume only the first actual submission. A reused, closed list
        // must not create fresh edges with stale phase/frame annotations.
        let mut window = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        window
            .get_or_insert_with(Window::default)
            .append(queue as u8, &mut r);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Node {
    phase: u32,
    queue: u8,
    // One contiguous phase invocation in a submitted recording. A -> B -> A
    // has three identities even within the same submission and queue.
    invocation: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Kind {
    Texture,
    Buffer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Hazard {
    Raw,
    War,
    Waw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Edge {
    src: Node,
    dst: Node,
    kind: Kind,
    hazard: Hazard,
}

#[derive(Default)]
struct Stats {
    frames: u64,
    lists: u64,
    textures: u64,
    buffers: u64,
    unknown: u64,
    skipped: u64,
    overflow: u64,
    hazards: [u64; 3],
    intra: u64,
    unmapped: u64,
    cross: u64,
    edges: HashMap<Edge, u64>,
    dropped_edges: u64,
}

impl Stats {
    fn edge(&mut self, src: Node, dst: Node, kind: Kind, hazard: Hazard) {
        if src == dst {
            self.intra += 1;
            return;
        }
        self.hazards[hazard as usize] += 1;
        self.unmapped += u64::from(src.phase == 0 || dst.phase == 0);
        self.cross += u64::from(src.queue != dst.queue);
        // Group after hazard classification to keep the report bounded.
        let edge = Edge {
            src: Node { invocation: 0, ..src },
            dst: Node { invocation: 0, ..dst },
            kind,
            hazard,
        };
        if self.edges.len() >= MAX_EDGES && !self.edges.contains_key(&edge) {
            self.dropped_edges += 1;
            return;
        }
        *self.edges.entry(edge).or_default() += 1;
    }
}

/// Last writer, and the latest reader from each queue since that write.
/// Repeated reads in the same phase do not multiply a producer edge.
#[derive(Default, Clone, Copy)]
struct History {
    writer: Option<Node>,
    readers: [Option<Node>; 2],
}

impl History {
    fn visit(&mut self, stats: &mut Stats, node: Node, kind: Kind, write: bool) {
        if write {
            if let Some(prev) = self.writer.replace(node) {
                stats.edge(prev, node, kind, Hazard::Waw);
            }
            for reader in std::mem::take(&mut self.readers).into_iter().flatten() {
                stats.edge(reader, node, kind, Hazard::War);
            }
        } else if self.readers[node.queue as usize].replace(node) != Some(node)
            && let Some(prev) = self.writer
        {
            stats.edge(prev, node, kind, Hazard::Raw);
        }
    }
}

#[derive(Clone, Copy)]
struct Segment {
    start: usize,
    end: usize,
    history: History,
}

/// A sorted partition. Splitting keeps the history on both sides. Holes
/// between disjoint intervals have empty histories and cost no page scans.
#[derive(Default)]
struct Buffer {
    parts: Vec<Segment>,
    frozen: bool,
}

impl Buffer {
    fn split(&mut self, at: usize) -> usize {
        let i = self.parts.partition_point(|s| s.end <= at);
        if let Some(&old) = self.parts.get(i)
            && old.start < at
        {
            self.parts[i].end = at;
            self.parts.insert(i + 1, Segment { start: at, ..old });
            return i + 1;
        }
        i
    }

    fn visit(
        &mut self,
        stats: &mut Stats,
        node: Node,
        write: bool,
        start: usize,
        end: usize,
    ) -> bool {
        if self.frozen {
            return false;
        }
        if self.parts.is_empty() {
            self.parts.push(Segment {
                start,
                end,
                history: History::default(),
            });
        }
        let low = self.parts[0].start;
        if start < low {
            self.parts.insert(
                0,
                Segment {
                    start,
                    end: low,
                    history: History::default(),
                },
            );
        }
        let high = self.parts.last().unwrap().end;
        if end > high {
            self.parts.push(Segment {
                start: high,
                end,
                history: History::default(),
            });
        }
        let a = self.split(start);
        let b = self.split(end);
        if self.parts.len() > MAX_SEGMENTS {
            // Do not infer future accesses from a history with missing writes.
            self.frozen = true;
            return false;
        }
        for part in &mut self.parts[a..b] {
            part.history.visit(stats, node, Kind::Buffer, write);
        }
        true
    }
}

#[derive(Default)]
struct Window {
    stats: Stats,
    frame: Option<u64>,
    partial: bool,
    accesses: usize,
    invocation: u32,
    textures: HashMap<usize, (Weak<HostTexture>, History)>,
    buffers: HashMap<u64, Buffer>,
}

static WINDOW: Mutex<Option<Window>> = Mutex::new(None);

impl Window {
    fn skip(&mut self, n: u64) {
        self.stats.skipped += n;
        if !self.partial {
            self.partial = true;
            self.stats.overflow += 1;
        }
    }

    fn append(&mut self, queue: u8, r: &mut Recording) {
        if self.frame.is_some_and(|prev| prev > r.frame) {
            self.stats.skipped += r.events.len() as u64 + std::mem::take(&mut r.skipped);
            r.events.clear();
            return;
        }
        if self.frame != Some(r.frame) {
            self.frame = Some(r.frame);
            self.stats.frames += 1;
            self.partial = false;
            self.accesses = 0;
            self.invocation = 0;
            self.textures.clear();
            self.buffers.clear();
        }
        self.stats.lists += 1;
        let detailed = crate::opt47::enabled(44);
        let limit = if detailed { MAX_FRAME * 4 } else { MAX_FRAME };
        let mut phase = None;
        for event in r.events.drain(..) {
            if self.accesses >= limit {
                self.skip(1);
                continue;
            }
            self.accesses += 1;
            if detailed && phase != Some(event.phase) {
                self.invocation += 1;
                phase = Some(event.phase);
            }
            let node = Node {
                invocation: self.invocation,
                phase: event.phase,
                queue,
            };
            match event.object {
                Object::Texture(key) => {
                    let Some(weak) = event.texture else {
                        self.skip(1);
                        continue;
                    };
                    let (_, history) = self
                        .textures
                        .entry(key)
                        .or_insert_with(|| (weak, History::default()));
                    history.visit(&mut self.stats, node, Kind::Texture, event.write);
                    self.stats.textures += 1;
                }
                Object::Buffer { id, start, end } => {
                    if !self.buffers.entry(id).or_default().visit(
                        &mut self.stats,
                        node,
                        event.write,
                        start,
                        end,
                    ) {
                        self.skip(1);
                        continue;
                    }
                    self.stats.buffers += 1;
                }
            }
            self.stats.unknown += u64::from(node.phase == 0);
        }
        if r.skipped != 0 {
            self.skip(std::mem::take(&mut r.skipped));
            // A list was truncated. Stop this frame at the gap.
            self.accesses = limit;
        }
    }
}

pub(crate) fn report(report: u64) {
    if !enabled() {
        return;
    }
    let window = WINDOW
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default();
    let Stats {
        frames,
        lists,
        textures,
        buffers,
        unknown,
        skipped,
        overflow,
        hazards: [raw, war, waw],
        intra,
        unmapped,
        cross,
        edges,
        dropped_edges,
    } = window.stats;
    let known = textures + buffers - unknown;
    let keys = edges.len();
    let shown = keys.min(TOP);
    let stride = stride();
    tracing::info!(
        "Opt40 graph report={report} frames={frames} lists={lists} textures={textures} buffers={buffers} unknown={unknown} skipped={skipped} raw={raw} war={war} waw={waw} cross={cross} keys={keys} shown={shown} known={known} intra={intra} unmapped={unmapped} overflow={overflow} dropped_edges={dropped_edges} stride={stride}"
    );
    let mut ranked: Vec<_> = edges.into_iter().collect();
    ranked.sort_unstable_by_key(|(edge, n)| (std::cmp::Reverse(*n), *edge));
    for (i, (edge, count)) in ranked.into_iter().take(TOP).enumerate() {
        let (src, dst, sq, dq) = (
            edge.src.phase,
            edge.dst.phase,
            edge.src.queue,
            edge.dst.queue,
        );
        let resource = match edge.kind {
            Kind::Texture => "texture",
            Kind::Buffer => "buffer",
        };
        let hazard = match edge.hazard {
            Hazard::Raw => "raw",
            Hazard::War => "war",
            Hazard::Waw => "waw",
        };
        let rank = i + 1;
        tracing::info!(
            "Opt40 edge report={report} rank={rank} src={src} dst={dst} sq={sq} dq={dq} resource={resource} hazard={hazard} count={count}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access(phase: u32, id: u64, write: bool, start: usize, end: usize) -> Event {
        Event {
            object: Object::Buffer { id, start, end },
            phase,
            write,
            texture: None,
        }
    }

    fn submit(window: &mut Window, frame: u64, queue: u8, events: Vec<Event>) {
        let mut list = Recording {
            frame,
            events,
            skipped: 0,
        };
        window.append(queue, &mut list);
        assert!(list.events.is_empty());
    }

    #[test]
    fn opt44_same_phase_across_invocations_is_not_an_intra_pass_access() {
        let mut stats = Stats::default();
        let mut h = History::default();
        let a = Node { phase: 3, queue: 0, invocation: 1 };
        h.visit(&mut stats, a, Kind::Buffer, true);
        h.visit(&mut stats, Node { invocation: 3, ..a }, Kind::Buffer, false);
        assert_eq!(stats.intra, 0);
        assert_eq!(stats.hazards, [1, 0, 0]);
    }

    #[test]
    fn buffer_intersections_are_half_open_and_do_not_alias_other_allocations() {
        let mut w = Window::default();
        submit(&mut w, 8, 0, vec![access(1, 1, true, 1024, 1056)]);
        submit(
            &mut w,
            8,
            1,
            vec![
                access(2, 1, false, 1056, 1088),
                access(2, 1, false, 992, 1024),
                access(2, 2, false, 1024, 1056),
            ],
        );
        assert_eq!(w.stats.hazards, [0; 3]);
        submit(
            &mut w,
            8,
            1,
            vec![
                access(2, 1, false, 1040, 1056),
                access(2, 1, false, 1040, 1056),
            ],
        );
        assert_eq!(w.stats.hazards, [1, 0, 0]);
        assert_eq!(w.stats.cross, 1);
        let e = Edge {
            src: Node { phase: 1, queue: 0, invocation: 0 },
            dst: Node { phase: 2, queue: 1, invocation: 0 },
            kind: Kind::Buffer,
            hazard: Hazard::Raw,
        };
        assert_eq!(w.stats.edges.get(&e), Some(&1));
        submit(&mut w, 8, 0, vec![access(3, 1, true, 1024, 1040)]);
        assert_eq!(w.stats.hazards, [1, 0, 1]);
        submit(&mut w, 8, 0, vec![access(3, 1, true, 1040, 1056)]);
        assert_eq!(w.stats.hazards, [1, 1, 2]);
        assert_eq!(w.stats.cross, 2);
    }

    #[test]
    fn latest_reader_on_each_queue_and_unknown_phase_are_observed() {
        let tex = |phase, write| Event {
            object: Object::Texture(1),
            phase,
            write,
            texture: Some(Weak::new()),
        };
        let mut w = Window::default();
        submit(&mut w, 8, 0, vec![tex(1, true), tex(2, false)]);
        submit(
            &mut w,
            8,
            1,
            vec![tex(0, false), tex(3, true), tex(3, true)],
        );
        assert_eq!(w.stats.hazards, [2, 2, 1]);
        assert_eq!(w.stats.intra, 1);
        assert_eq!(w.stats.unmapped, 2);
        assert_eq!(w.stats.unknown, 1);
        assert_eq!(w.stats.cross, 3);
        assert_eq!(w.stats.textures, 5);
    }

    #[test]
    fn no_edges_across_frames_and_drop_late_recordings() {
        let mut w = Window::default();
        submit(&mut w, 8, 0, vec![access(1, 1, true, 0, 32)]);
        submit(&mut w, 16, 1, vec![access(2, 1, false, 0, 32)]);
        submit(&mut w, 8, 0, vec![access(3, 1, true, 0, 32)]);
        assert_eq!(w.stats.frames, 2);
        assert_eq!(w.stats.hazards, [0; 3]);
        assert_eq!(w.stats.skipped, 1);
        assert_eq!(w.stats.buffers, 2);
    }

    #[test]
    fn fragmented_buffer_is_quarantined_without_poisoning_other_buffers() {
        let mut w = Window::default();
        let mut events: Vec<_> = (0..=MAX_SEGMENTS)
            .map(|i| access(1, 1, true, i, i + 1))
            .collect();
        events.push(access(1, 2, true, 0, 1));
        submit(&mut w, 8, 0, events);
        submit(
            &mut w,
            8,
            1,
            vec![access(2, 1, false, 0, 1), access(2, 2, false, 0, 1)],
        );
        assert_eq!(w.stats.overflow, 1);
        assert_eq!(w.stats.skipped, 2);
        assert_eq!(w.stats.hazards, [1, 0, 0]);
    }

    #[test]
    fn truncated_recording_prevents_inference_past_the_gap() {
        let mut w = Window::default();
        let mut r = Recording {
            frame: 8,
            events: vec![access(1, 1, true, 0, 4)],
            skipped: 4,
        };
        w.append(0, &mut r);
        submit(&mut w, 8, 1, vec![access(2, 1, false, 0, 4)]);
        assert_eq!(w.stats.overflow, 1);
        assert_eq!(w.stats.skipped, 5);
        assert_eq!(w.stats.hazards, [0; 3]);
        submit(
            &mut w,
            16,
            0,
            vec![access(1, 1, true, 0, 4), access(2, 1, false, 0, 4)],
        );
        assert_eq!(w.stats.hazards, [1, 0, 0]);
    }
}
