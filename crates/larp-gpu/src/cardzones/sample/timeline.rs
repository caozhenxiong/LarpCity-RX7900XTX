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
    shifted(a, b, 0)
}

fn shifted(a: &[(i64, i64)], b: &[(i64, i64)], shift: i64) -> i64 {
    let (mut i, mut j, mut ns) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        let right = b[j].1.saturating_add(shift);
        let end = a[i].1.min(right);
        let start = a[i].0.max(b[j].0.saturating_add(shift));
        if end > start {
            ns += end - start;
        }
        if a[i].1 == end {
            i += 1;
        }
        if right == end {
            j += 1;
        }
    }
    ns
}

type Clock = (u64, u64, u64);
type Calibration = ([Clock; 2], u64);

fn calibrations() -> Option<Calibration> {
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

// Opt70: compare a second pair of GetClockCalibration anchors against
// the first mapping. Units are ns for the WHOLE landed window. This is an
// observed sensitivity test, not an upper bound on bias, drift or preemption.
fn residual(first: Clock, next: Clock, qhz: u64) -> Option<i64> {
    if first.1 != next.1 || first.1 == 0 || qhz == 0 {
        return None;
    }
    let gpu = i128::from(next.0.checked_sub(first.0)?) * 1_000_000_000 / i128::from(first.1);
    let qpc = i128::from(next.2.checked_sub(first.2)?) * 1_000_000_000 / i128::from(qhz);
    i64::try_from(qpc - gpu).ok()
}

fn uncertainty(first: Calibration, next: Calibration) -> Option<(i64, i64, i64)> {
    let ([g, c], qhz) = first;
    let ([g2, c2], qhz2) = next;
    if qhz != qhz2 {
        return None;
    }
    let dg = residual(g, g2, qhz)?;
    let dc = residual(c, c2, qhz)?;
    // Allow one tick on each device queue and both CPU anchors.
    let tick = |hz| 1_000_000_000u64.div_ceil(hz) as i64;
    let rounding = tick(g.1) + tick(c.1) + 2 * tick(qhz);
    let shift = dg.checked_sub(dc)?.checked_abs()?.checked_add(rounding)?;
    Some((dg, dc, shift))
}

fn min_gap(a: &[(i64, i64)], b: &[(i64, i64)]) -> Option<i64> {
    let (mut i, mut j) = (0, 0);
    let mut best = None;
    while i < a.len() && j < b.len() {
        let start = a[i].0.max(b[j].0);
        let end = a[i].1.min(b[j].1);
        if start <= end {
            return Some(0);
        }
        let gap = start.checked_sub(end)?;
        best = Some(gap.min(best.unwrap_or(gap)));
        if a[i].1 == end {
            i += 1;
        } else {
            j += 1;
        }
    }
    best
}

fn clocks70(
    window: u8,
    frames: f64,
    first: Calibration,
    next: Option<Calibration>,
    a: &[(i64, i64)],
    b: &[(i64, i64)],
    dropped: usize,
) {
    let ([(_, gfx_hz, _), (_, async_hz, _)], qpc_hz) = first;
    let jitter = next.and_then(|second| uncertainty(first, second));
    let gap_ns = min_gap(a, b).unwrap_or(-1);
    let (dg, dc, shift_ns) = jitter.unwrap_or((0, 0, -1));
    let common_ns = match (a.first(), a.last(), b.first(), b.last()) {
        (Some(g0), Some(g1), Some(c0), Some(c1)) => {
            g1.1.min(c1.1).saturating_sub(g0.0.max(c0.0)).max(0)
        }
        _ => 0,
    };
    let valid = u8::from(jitter.is_some() && dropped == 0 && gap_ns >= 0 && common_ns > 0);
    let (overlap_ns, minus_ns, plus_ns) = if valid == 1 {
        (intersection(a, b), shifted(a, b, -shift_ns), shifted(a, b, shift_ns))
    } else {
        (-1, -1, -1)
    };
    tracing::info!(
        "Opt70 clocks window={window} valid={valid} frames={frames:.0} gfx_hz={gfx_hz} async_hz={async_hz} \
         qpc_hz={qpc_hz} gfx_residual_ns={dg} async_residual_ns={dc} shift_ns={shift_ns} \
         overlap_ns={overlap_ns} minus_ns={minus_ns} plus_ns={plus_ns} gap_ns={gap_ns} common_ns={common_ns}"
    );
}

pub(super) fn report(window: u8, frames: f64) -> bool {
    let Intervals {
        lists: [a, b],
        dropped,
    } = std::mem::take(&mut *LANDED.lock().unwrap_or_else(|e| e.into_inner()));
    let (na, nb) = (a.len(), b.len());
    let mut times = [f64::NAN; 3];
    let probe = crate::opt58::probe70();
    if frames > 0.
        && let Some(([g, c], qhz)) = calibrations()
    {
        let next = if probe { calibrations() } else { None };
        let a = calibrated(a, g, g.2, qhz);
        let b = calibrated(b, c, g.2, qhz);
        crate::opt62::aligned(window, g.2, qhz, &a, &b, dropped);
        if probe {
            clocks70(window, frames, ([g, c], qhz), next, &a, &b, dropped);
        }
        let total = |r: &[(i64, i64)]| r.iter().map(|&(x, y)| y - x).sum::<i64>();
        times = [total(&a), total(&b), intersection(&a, &b)].map(|ns| ns as f64 / 1e6 / frames);
    } else {
        // Drain CPU rows even when calibration failed. Do not leak into the next window.
        crate::opt62::aligned(window, 0, 0, &[], &[], dropped);
        if probe {
            clocks70(window, frames, ([(0, 0, 0); 2], 0), None, &[], &[], dropped);
        }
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

#[test]
fn opt70_clock_sensitivity_uses_each_queue_timebase() {
    let g = (10, 1_000_000, 100);
    let c = (70, 2_000_000, 120);
    let qhz = 10_000_000;
    let first = ([g, c], qhz);
    let next = ([(12, g.1, 123), (74, c.1, 135)], qhz);
    // 300 ns and -500 ns relative to the first anchors. Tick rounding
    // adds 1000 + 500 + 2 * 100 ns to the relative 800 ns shift.
    assert_eq!(uncertainty(first, next), Some((300, -500, 2500)));
    assert_eq!(uncertainty(first, (next.0, qhz + 1)), None);
    assert_eq!(residual(g, (12, g.1 + 1, 123), qhz), None);
    assert_eq!(residual(g, (9, g.1, 123), qhz), None);
    assert_eq!(residual(g, (12, g.1, 99), qhz), None);
    assert_eq!(residual(g, g, 0), None);
}

#[test]
fn opt70_zero_overlap_can_be_close_to_a_clock_boundary() {
    let a = [(1, 10), (28, 40)];
    let b = [(12, 25)];
    assert_eq!(intersection(&a, &b), 0);
    assert_eq!(min_gap(&a, &b), Some(2));
    assert_eq!(min_gap(&b, &a), Some(2));
    assert_eq!(min_gap(&a, &[]), None);
    assert_eq!(min_gap(&a, &[(10, 20)]), Some(0));
    assert_eq!(shifted(&a, &b, -2), 0);
    assert_eq!(shifted(&a, &b, -4), 2);
    assert_eq!(shifted(&a, &b, 4), 1);
    assert_eq!(shifted(&a, &b, 4), shifted(&b, &a, -4));
}
