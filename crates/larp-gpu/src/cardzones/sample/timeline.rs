//! Compare completed title-list timestamp intervals across the two DIRECT
//! queues. Convert each clock to the same CPU QPC timebase before intersecting.
//! These spans include stalls and preemption; they do not prove simultaneous
//! shader occupancy. A list still in flight can land in a later window.
use std::sync::Mutex;

const MAX_LISTS: usize = 65536;
type Span = (u64, u64);
#[derive(Default)]
struct Intervals {
    lists: [Vec<Span>; 2],
    dropped: usize,
}
static LANDED: Mutex<Intervals> = Mutex::new(Intervals {
    lists: [Vec::new(), Vec::new()],
    dropped: 0,
});

pub(in crate::cardzones) fn interval(queue: usize, ticks: &[u64]) {
    if !super::opt07() || ticks.len() < 2 {
        return;
    }
    let first = ticks[0];
    let last = ticks[ticks.len() - 1];
    let mut landed = LANDED.lock().unwrap_or_else(|e| e.into_inner());
    if last < first || landed.lists[queue].len() >= MAX_LISTS {
        landed.dropped += 1;
    } else if last > first {
        landed.lists[queue].push((first, last));
    }
}

// Nanoseconds relative to the first calibration. Subtract before scaling
// to keep the precision of long-running clocks. Neither queue is assumed
// to have the same origin or frequency as the other.
fn calibrated(
    lists: Vec<Span>,
    (tick, hz, qpc): (u64, u64, u64),
    origin: u64,
    qhz: u64,
) -> Vec<(i64, i64)> {
    let offset = (i128::from(qpc) - i128::from(origin)) * 1_000_000_000 / i128::from(qhz);
    let shift = |t: u64| {
        (offset + (i128::from(t) - i128::from(tick)) * 1_000_000_000 / i128::from(hz)) as i64
    };
    let mut rows: Vec<_> = lists
        .into_iter()
        .map(|(a, b)| (shift(a), shift(b)))
        .collect();
    rows.sort_unstable();
    let mut n = 0usize;
    for i in 0..rows.len() {
        let (a, b) = rows[i];
        if n != 0 && rows[n - 1].1 >= a {
            rows[n - 1].1 = rows[n - 1].1.max(b);
        } else {
            rows[n] = (a, b);
            n += 1;
        }
    }
    rows.truncate(n);
    rows
}

fn intersection(a: &[(i64, i64)], b: &[(i64, i64)]) -> i64 {
    let (mut i, mut j, mut ns) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        let end = a[i].1.min(b[j].1);
        let start = a[i].0.max(b[j].0);
        if end > start {
            ns += end - start;
        }
        if a[i].1 <= b[j].1 {
            i += 1;
        }
        if b[j].1 == end {
            j += 1;
        }
    }
    ns
}

fn calibrations() -> Option<([(u64, u64, u64); 2], u64)> {
    let host = crate::host::host_if_initialized()?;
    let mut qhz = 0;
    // SAFETY: plain clock query with valid output storage.
    if unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut qhz) } == 0
        || qhz <= 0
    {
        return None;
    }
    let clocks = [host.calibration(0)?, host.calibration(1)?];
    clocks
        .iter()
        .all(|&(_, hz, _)| hz > 0)
        .then_some((clocks, qhz as u64))
}

pub(super) fn report(window: u8, frames: f64) -> bool {
    let Intervals {
        lists: [a, b],
        dropped,
    } = std::mem::take(&mut *LANDED.lock().unwrap_or_else(|e| e.into_inner()));
    let (na, nb) = (a.len(), b.len());
    let mut times = [f64::NAN; 3];
    if frames > 0.
        && let Some(([g, c], qhz)) = calibrations()
    {
        let a = calibrated(a, g, g.2, qhz);
        let b = calibrated(b, c, g.2, qhz);
        crate::opt62::aligned(window, g.2, qhz, &a, &b, dropped);
        let total = |r: &[(i64, i64)]| r.iter().map(|&(x, y)| y - x).sum::<i64>();
        times = [total(&a), total(&b), intersection(&a, &b)].map(|ns| ns as f64 / 1e6 / frames);
    } else {
        // Drain CPU rows even when calibration failed. Do not leak into the next window.
        crate::opt62::aligned(window, 0, 0, &[], &[], dropped);
    }
    let tag = super::tag();
    tracing::info!(
        "{tag} GPU timeline window={window} gfx_lists={na} async_lists={nb} lost_intervals={dropped} \
        gfx_span_ms={:.6} async_span_ms={:.6} overlap_ms={:.6}",
        times[0],
        times[1],
        times[2]
    );
    dropped == 0 && times[0].is_finite() && times[0] > 0.
}

#[test]
fn calibration_handles_different_queue_epochs_units_and_overlapping_lists() {
    // [0,4) and [7,8) ms, [2,5) and [6,9) ms. QPC epoch offset 1ms.
    let a = calibrated(
        vec![(107, 108), (101, 104), (100, 102)],
        (100, 1000, 20),
        20,
        1000,
    );
    let b = calibrated(vec![(502, 508), (510, 516)], (500, 2000, 21), 20, 1000);
    assert_eq!(a.len(), 2);
    assert_eq!(intersection(&a, &b), 3_000_000);
    assert_eq!(intersection(&b, &a), 3_000_000);
    assert_eq!(intersection(&a, &[]), 0);
    assert_eq!(intersection(&[(0, 21)], &[(21, 24)]), 0);
    assert_eq!(intersection(&a, &a), 5_000_000);
}
