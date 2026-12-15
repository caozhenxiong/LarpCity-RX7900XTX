//! Budgeted graphics PSO prefetch for the RX test launcher.
//! Hints select existing Pending objects. They never supply a blob name,
//! skip identity checks, impersonate a draw, or change a shader.
use super::{DRAWN_COMMIT_LOW, NOT_QUEUED, PHASES_DONE, Pending};
use std::collections::HashSet;
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

pub(super) const HOT: u8 = 1;
const RELATED: u8 = 2;
const LIVE: u8 = 3;
const MAX_HOT: usize = 24;
const RELATED_LIMIT: u64 = 24;
const LIVE_LIMIT: u64 = 24;

#[derive(Default)]
struct Plan {
    exact: HashSet<String>,
    // Opt70 keeps the first valid occurrence in the learner's cost order.
    order: Vec<String>,
    mesh: HashSet<String>,
    pixel: HashSet<String>,
}

impl Plan {
    #[cfg(test)]
    fn parse(text:&str)->Self { Self::read(text,false) }
    fn read(text: &str, extended: bool) -> Self {
        let mut plan = Self::default();
        for line in text.lines().take(128) {
            if extended && let Some(id) = line.strip_prefix("exact ") {
                if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                    if plan.exact.insert(id.to_ascii_lowercase()) {
                        plan.order.push(id.to_ascii_lowercase());
                    }
                    if plan.exact.len() == MAX_HOT {
                        break;
                    }
                }
                continue;
            }
            let mut fields = line.split_ascii_whitespace();
            let (Some(key), Some(mesh), Some(pixel), None) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let valid = |s: &str, n| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
            if !valid(key, 32)
                || !valid(mesh, 16)
                || !valid(pixel, 16)
                || !plan.exact.insert(key.to_ascii_lowercase())
            {
                continue;
            }
            plan.order.push(key.to_ascii_lowercase());
            plan.mesh.insert(mesh.to_ascii_lowercase());
            plan.pixel.insert(pixel.to_ascii_lowercase());
            if plan.exact.len() == MAX_HOT {
                break;
            }
        }
        plan
    }

    fn target<'a>(&self, key: &str, shaders: impl Iterator<Item = (&'a str, &'a str)>) -> u8 {
        if self.exact.contains(key) {
            return HOT;
        }
        let mut mesh = false;
        let mut pixel = false;
        let mut matches = false;
        for (stage, hash) in shaders {
            match stage {
                "mesh" => {
                    mesh = true;
                    matches |= self.mesh.contains(hash);
                }
                "pixel" => {
                    pixel = true;
                    matches |= self.pixel.contains(hash);
                }
                _ => return 0,
            }
        }
        if mesh && pixel && matches { RELATED } else { 0 }
    }
}

static PLAN: OnceLock<Option<Plan>> = OnceLock::new();

pub(super) fn ordered() -> &'static [String] {
    PLAN.get()
        .and_then(Option::as_ref)
        .map_or(&[], |plan| plan.order.as_slice())
}

pub(super) fn rank(key: &str) -> Option<usize> {
    ordered().iter().position(|candidate| candidate == key)
}

pub(super) fn load() {
    PLAN.get_or_init(|| {
        if std::env::var("LARP_OPT17_PREFETCH").as_deref() != Ok("1")
            || !cfg!(target_os = "windows")
            || !super::amd_host()
            || !super::keep_drawn_pipelines_enabled()
            || super::keep_graphics_pipelines()
        {
            return None;
        }
        let path = super::super::blobs::dir()?.join("opt17-hints.txt");
        let text = std::fs::metadata(&path)
            .ok()
            .filter(|meta| meta.len() <= 16384)
            .and_then(|_| std::fs::read_to_string(&path).ok())
            .unwrap_or_default();
        let plan = Plan::read(&text,std::env::var("LARP_OPT36_PSO").as_deref()==Ok("1"));
        tracing::info!(
            "Opt19 plan hot_keys={} related_budget={} live_budget={}",
            plan.exact.len(),
            RELATED_LIMIT,
            LIVE_LIMIT
        );
        Some(plan)
    });
}

static HOT_COUNT: AtomicU64 = AtomicU64::new(0);
static RELATED_COUNT: AtomicU64 = AtomicU64::new(0);
static LIVE_COUNT: AtomicU64 = AtomicU64::new(0);
static KEPT: AtomicU64 = AtomicU64::new(0);
static PAUSED: AtomicU64 = AtomicU64::new(0);
static READY: AtomicU64 = AtomicU64::new(0);
static PENDING: AtomicU64 = AtomicU64::new(0);

fn reserve(counter: &AtomicU64, limit: u64) -> bool {
    counter
        .fetch_update(Relaxed, Relaxed, |n| (n < limit).then_some(n + 1))
        .is_ok()
}

fn mark(p: &Pending, kind: u8) {
    if kind == 0
        || p.prefetch
            .compare_exchange(0, kind, Relaxed, Relaxed)
            .is_err()
    {
        return;
    }
    let (counter, limit) = match kind {
        HOT => (&HOT_COUNT, MAX_HOT as u64),
        RELATED => (&RELATED_COUNT, RELATED_LIMIT),
        LIVE => (&LIVE_COUNT, LIVE_LIMIT),
        _ => unreachable!(),
    };
    if !reserve(counter, limit) {
        p.prefetch.store(0, Relaxed);
    }
}

pub(super) fn listed(p: &Pending) {
    let Some(Some(plan)) = PLAN.get() else {
        return;
    };
    if p.graphics.is_none() || p.base.is_some() || p.computes() {
        return;
    }
    // The title and catalog can discover the same object concurrently.
    // Even when already resident, account for a confirmed exact match.
    if p.made.get().is_some() && !(super::opt65::enabled() && plan.exact.contains(p.key())) {
        return;
    }
    let kind = plan.target(
        p.key(),
        p.shaders.iter().map(|s| (s.stage, s.hash.as_str())),
    );
    // Don't charge a previously drawn sibling against the speculative budget.
    if kind == RELATED && (super::drawn_before(p.key()) || DRAWN_COMMIT_LOW.load(Relaxed)) {
        return;
    }
    mark(p, kind);
    if kind == HOT && super::opt65::enabled() {
        super::opt65::event("listed", p, crate::frame::current(), 0);
    }
}

// Only the title's own post-load creations, never the entire catalog.
// A dormant, disk-warmed PSO can now be queued ahead of its first bind.
pub(super) fn created(p: &Pending) {
    // An exact hint absent from the on-disk catalog can still be recognized
    // when the title supplies its description. Never invent that description,
    // consume a LIVE slot or bypass the memory check in admitted().
    if p.prefetch.load(Relaxed) == 0
        && p.graphics.is_some()
        && p.base.is_none()
        && !p.computes()
        && p.asked.load(Relaxed) == u64::MAX
        && let Some(Some(plan)) = PLAN.get()
        && plan.exact.contains(p.key())
        && super::opt65::enabled()
    {
        mark(p, HOT);
        super::opt65::event("created", p, crate::frame::current(), 0);
        return;
    }
    if !PHASES_DONE.load(Relaxed)
        || !matches!(PLAN.get(), Some(Some(_)))
        || p.prefetch.load(Relaxed) != 0
        || p.made.get().is_some()
        || p.graphics.is_none()
        || p.base.is_some()
        || p.computes()
        || p.asked.load(Relaxed) != u64::MAX
        || p.queue_state.load(Relaxed) != NOT_QUEUED
        || DRAWN_COMMIT_LOW.load(Relaxed)
        || LIVE_COUNT.load(Relaxed) >= LIVE_LIMIT
        || !super::workers()
    {
        return;
    }
    mark(p, LIVE);
    if p.prefetch.load(Relaxed) == LIVE && super::opt65::enabled() {
        super::opt65::event("created", p, crate::frame::current(), 0);
    }
}

// Called by the ordinary compiler worker. Never query commit on the draw
// path. A real request still wins under QUEUE even when retention pauses.
pub(super) fn admitted(p: &Pending) -> bool {
    let kind = p.prefetch.load(Relaxed);
    if kind == 0 || p.asked.load(Relaxed) != u64::MAX {
        return false;
    }
    super::refresh_drawn_commit_guard();
    if DRAWN_COMMIT_LOW.load(Relaxed) {
        PAUSED.fetch_add(1, Relaxed);
        return false;
    }
    true
}

pub(super) fn kept(p: &Pending) {
    KEPT.fetch_add(1, Relaxed);
    if p.prefetch.load(Relaxed) == HOT {
        tracing::info!("Opt19 priority resident pso={}", p.key());
    }
}

pub(super) fn first_ask(p: &Pending, frame: u64) {
    let kind = p.prefetch.load(Relaxed);
    let ready = matches!(p.made.get(), Some(Some(_)));
    super::opt70::first(p, frame, kind, ready);
    if kind == 0 {
        return;
    }
    (if ready { &READY } else { &PENDING }).fetch_add(1, Relaxed);
    tracing::info!("Opt19 first pso={} kind={kind} ready={ready}", p.key());
    // A worker can finish while the legacy record is written. Use the
    // same observation, never re-read readiness after logging.
    super::opt65::first(p, frame, ready);
}

pub(crate) fn report(report: u64) {
    if report == 0 && !matches!(PLAN.get(), Some(Some(_))) {
        return;
    }
    let [hot, related, live, kept, paused, ready, pending] = [
        &HOT_COUNT,
        &RELATED_COUNT,
        &LIVE_COUNT,
        &KEPT,
        &PAUSED,
        &READY,
        &PENDING,
    ]
    .map(|v| v.load(Relaxed));
    let tag = match crate::cardzones::sample::tag() { "Opt40" => "Opt40", "Opt30" => "Opt30", "Opt25" => "Opt25", _ => "Opt19" };
    tracing::info!(
        "{tag} prefetch report={report} hot={hot} related={related} live={live} kept={kept} paused={paused} first_ready={ready} first_pending={pending}"
    );
    if let Some(Some(plan)) = PLAN.get() && super::opt65::enabled() {
        super::opt65::report(report, &plan.exact);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const M: &str = "0112233445566778";
    const P: &str = "ba9876543210abcd";
    #[test]
    fn opt36_exact_keys_never_expand_into_shader_families(){
        let id="0123456789abcdef0123456789abcdef";
        let text=format!("exact {id}\nexact {id} junk\nexact x\nexact {id}4");
        assert!(Plan::parse(&text).exact.is_empty());
        let plan=Plan::read(&text,true);
        assert_eq!(plan.exact.len(),1);
        assert_eq!(plan.target(id,std::iter::empty()),HOT);
        assert!(plan.mesh.is_empty() && plan.pixel.is_empty());
    }

    #[test]
    fn opt70_cost_order_uses_first_valid_occurrence_and_same_cap() {
        let rows = (0..40).map(|i| format!("exact {i:032x}\n")).collect::<String>();
        let plan = Plan::read(
            &format!("exact nonsense\nexact {KEY}\n{KEY} {M} {P}\n{rows}"),
            true,
        );
        assert_eq!(plan.order.len(), MAX_HOT);
        assert_eq!(plan.order[0], KEY);
        assert_eq!(plan.order[1], format!("{:032x}", 0));
        assert_eq!(plan.order.last().unwrap(), &format!("{:032x}", MAX_HOT - 2));
        assert!(plan.order.iter().all(|key| plan.exact.contains(key)));
    }

    #[test]
    fn opt17_only_trusted_shape_and_stage_pairs() {
        let plan = Plan::parse(&format!(
            "{KEY} {M} {P}\n{KEY} {P} {M}\n{KEY} {P} ../x\nbad {P} {M}"
        ));
        assert_eq!(plan.exact.len(), 1);
        assert_eq!(plan.target(KEY, std::iter::empty()), HOT);
        assert_eq!(
            plan.target("other", [("mesh", M), ("pixel", M)].into_iter()),
            RELATED
        );
        assert_eq!(
            plan.target("other", [("mesh", P), ("pixel", P)].into_iter()),
            RELATED
        );
        assert_eq!(
            plan.target("other", [("mesh", P), ("pixel", M)].into_iter()),
            0
        );
        assert_eq!(plan.target("other", [("compute", M)].into_iter()), 0);
        assert_eq!(
            plan.target("other", [("vertex", M), ("pixel", P)].into_iter()),
            0
        );
    }

    #[test]
    fn opt17_caps_untrusted_input_and_concurrent_admissions() {
        let rows = (0..80)
            .map(|i| format!("{i:032x} {M} {P}\n"))
            .collect::<String>();
        assert_eq!(Plan::parse(&rows).exact.len(), MAX_HOT);
        let count = AtomicU64::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..64 {
                        reserve(&count, LIVE_LIMIT);
                    }
                });
            }
        });
        assert_eq!(count.load(Relaxed), LIVE_LIMIT);
        assert!(!reserve(&count, LIVE_LIMIT));
    }
}
