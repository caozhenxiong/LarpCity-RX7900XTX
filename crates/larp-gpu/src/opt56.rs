//! Opt56–60 uses a separate profile. All eight Opt55 bits retain their meaning.
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub(crate) mod texture56;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Off,
    Base,
    Trace,
    Capture,
    Retain,
    RetainTrace,
}

impl Mode {
    fn parse(s: &str) -> Self {
        match s {
            "base" => Self::Base,
            "trace" => Self::Trace,
            "capture" => Self::Capture,
            "retain" => Self::Retain,
            "retain_trace" => Self::RetainTrace,
            _ => Self::Off,
        }
    }
    fn tracing(self) -> bool {
        matches!(self, Self::Trace | Self::Capture | Self::RetainTrace)
    }
    fn candidate(self) -> bool {
        matches!(self, Self::Retain | Self::RetainTrace)
    }
}

#[inline]
fn mode() -> Mode {
    static PROFILE: OnceLock<Mode> = OnceLock::new();
    *PROFILE.get_or_init(|| Mode::parse(&std::env::var("LARP_OPT56_MODE").unwrap_or_default()))
}

#[inline]
pub(crate) fn diagnose() -> bool {
    mode().tracing() && crate::opt55::diagnose() && crate::opt55::enabled(48)
}

#[inline]
pub(crate) fn capture() -> bool {
    mode() == Mode::Capture && diagnose() && crate::opt55::enabled(54)
}

/// Opt69 is a diagnostic consumer of Opt54 marks. No shader or pipeline
/// choice is made here. The adapter can be unavailable during startup,
/// so cache only the requested flags.
#[inline]
pub(crate) fn gpu69() -> bool {
    static REQUEST: OnceLock<bool> = OnceLock::new();
    *REQUEST.get_or_init(|| {
        std::env::var("LARP_OPT69_GPU").as_deref() == Ok("1")
            && std::env::var("LARP_OPT64_PHASES").as_deref() == Ok("1")
    }) && diagnose()
        && crate::opt55::enabled(54)
}

// Cache requests only. The adapter gate may still be initializing.
#[inline]
pub(crate) fn probe71() -> bool {
    static REQUEST: OnceLock<bool> = OnceLock::new();
    *REQUEST.get_or_init(|| std::env::var("LARP_OPT71").as_deref() == Ok("1")) && diagnose()
}

#[inline]
pub(crate) fn bindings73() -> bool {
    static REQUEST: OnceLock<bool> = OnceLock::new();
    *REQUEST.get_or_init(|| std::env::var("LARP_OPT73").as_deref() == Ok("1")) && crate::opt55::enabled(48)
}

fn retain_enabled() -> bool {
    mode().candidate() && mode().tracing() == crate::opt55::diagnose() && crate::opt55::enabled(48)
}

pub(crate) fn mirror_enabled() -> bool {
    static REQUESTED: OnceLock<bool> = OnceLock::new();
    *REQUESTED.get_or_init(|| std::env::var("LARP_OPT59_MIRROR").as_deref() == Ok("1"))
        && mode() != Mode::Off && crate::opt55::enabled(48)
}

thread_local! {
    static IN_SEND: Cell<bool> = const { Cell::new(false) };
}

pub(crate) struct Scope(bool);
impl Drop for Scope {
    fn drop(&mut self) {
        if self.0 {
            IN_SEND.set(false);
        }
    }
}

#[inline]
pub(crate) fn retention_scope() -> Scope {
    Scope(retain_enabled() && !IN_SEND.replace(true))
}

#[inline]
pub(crate) fn retain_here() -> bool {
    IN_SEND.get()
}

/// Same resource references only. The caller has already written the descriptor.
#[inline]
pub(crate) fn same_resource<T>(old: &Option<T>, next: &Option<T>, eq: impl FnOnce(&T, &T) -> bool) -> bool {
    old.as_ref().zip(next.as_ref()).is_some_and(|(a, b)| eq(a, b))
}

static LAST_REPORT: AtomicU64 = AtomicU64::new(0);

pub(crate) fn report(report: u64) -> [u16; 3] {
    if mode() == Mode::Off {
        return [0; 3];
    }
    if LAST_REPORT.swap(report, Relaxed) == 0 {
        if std::env::var_os("LARP_OPT73").is_some() {
            tracing::info!(
                "Opt73 policy probe71={} shader72={} bindings73={}",
                u8::from(probe71()),
                u8::from(std::env::var("LARP_OPT72").as_deref() == Ok("1")),
                u8::from(bindings73())
            );
        }
        tracing::info!("Opt59 mirror report={report} enabled={}", u8::from(mirror_enabled()));
        tracing::info!(
            "Opt56 policy report={report} profile={:?} diagnose={} capture={} retain={}",
            mode(), u8::from(diagnose()), u8::from(capture()), u8::from(retain_enabled())
        );
    }
    crate::texevents::opt59::report(report);
    crate::opt67::report(report);
    if !diagnose() {
        return [0; 3];
    }
    if probe71() {
        crate::host::opt71::report(report);
    }
    texture56::report(report);
    crate::opt57::report(report);
    crate::opt58::report(report)
}

/// Called once from normal title teardown. Never include the incomplete
/// interval in a window comparison. Opt57 has its own context drain.
pub fn flush_opt56() {
    crate::pipeline::finish65();
    // Same evidence for Play and its all-off baseline, including the partial
    // final interval. The counters denote conflicts, not proven pixel errors.
    if std::env::var("LARP_OPT67_SIZES").as_deref() == Ok("1") {
        tracing::info!(
            "Opt67 reads stale={} overlap={}",
            crate::regions::STALE[0].load(Relaxed),
            crate::regions::WINDOW_READS_TAKEN.load(Relaxed)
        );
    }
    if diagnose() {
        let report = LAST_REPORT.load(Relaxed) + 1;
        tracing::info!("Opt56 partial report={report} shutdown=1");
        crate::texevents::opt59::report(report);
        texture56::report(report);
        crate::opt58::report(report);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "run alone in capture and retain_trace profiles on RX 7900 XTX"]
    fn opt56_real_submission_and_slot_lifetime() {
        use crate::descriptor::host::HostHeap;
        use texture56::Phase;
        larp_core::logging::init();
        let host = crate::host::host().expect("D3D12");
        assert!(diagnose() && crate::opt47::enabled(41));
        let heap = HostHeap::new(false, 8).expect("view heap");
        let (a, _) = host.upload_buffer(crate::hostmem::Pool::Upload, 256).unwrap();
        let (b, _) = host.upload_buffer(crate::hostmem::Pool::Upload, 256).unwrap();
        {
            let _scope = retention_scope();
            assert_eq!(retain_here(), mode() == Mode::RetainTrace);
            let _tx = texture56::Scope::begin(110, 0);
            heap.check_retention56(&a, &b);
            for p in [Phase::Take, Phase::Due, Phase::Linger, Phase::Done] {
                texture56::phase(p);
            }
        }
        assert!(!retain_here() && !texture56::active());
        for _ in 0..3 {
            let list = host.new_list().unwrap();
            list.close();
            host.execute(&[&list]);
            list.release();
        }
        for us in [52_793, 31_000, 139_876, 33_000] {
            crate::opt55::present(us);
        }
        report(1);
        crate::flush_opt57();
        flush_opt56();
    }

    #[test]
    fn opt56_profiles_keep_capture_out_of_scoring() {
        for s in ["", "0", "diagnostics", "RETAIN"] {
            assert_eq!(Mode::parse(s), Mode::Off);
        }
        for s in ["base", "trace", "capture"] {
            assert!(!Mode::parse(s).candidate());
        }
        assert!(!Mode::Retain.tracing());
        assert!(Mode::RetainTrace.tracing() && Mode::RetainTrace.candidate());
    }

    #[test]
    fn opt59_preserves_slot_identity_and_retires_changed_resources() {
        use std::sync::Arc;
        let a = Arc::new(42);
        let b = Arc::new(42);
        let mut slot = None;
        let mut retired = vec![];
        let mut skipped = 0;
        let mut views = vec![];
        for (view, next) in [Some(a.clone()), Some(a.clone()), Some(b.clone()), None, None].into_iter().enumerate() {
            views.push(view);
            if same_resource(&slot, &next, Arc::ptr_eq) {
                skipped += 1;
            } else if let Some(old) = std::mem::replace(&mut slot, next) {
                retired.push(old);
            }
        }
        assert_eq!(skipped, 1);
        assert_eq!(views, [0, 1, 2, 3, 4]);
        assert!(slot.is_none());
        assert_eq!(retired.len(), 2);
        assert!(Arc::ptr_eq(&retired[0], &a) && Arc::ptr_eq(&retired[1], &b));
    }
}
