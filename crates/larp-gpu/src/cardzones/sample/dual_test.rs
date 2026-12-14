use super::super::{FULL, PAGE, SUMS, Sending, landed, mark, times};
use super::{SAMPLE, active, after_report, clock, paged, requested, tag};
use crate::queues::{COMPUTE, GRAPHICS};
use std::borrow::Cow;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};

// Different labels make a misattributed queue apparent in the samples.
const SHADER: [&str; 2] = [
    "draws: vertex 1111222233334444 + pixel 0123456789abcdef",
    "compute fedcba9876543210",
];
const OTHER: [&str; 2] = ["layer: Opt07 graphics test", "layer: Opt07 compute test"];

#[test]
#[ignore = "run alone with LARP_CARD_TIMES=opt07 and D3D12"]
fn opt07_sample_on_dual_queues() {
    larp_core::logging::init();
    assert!(requested() && paged() && !active() && !times());
    assert!(matches!(tag(), "Opt07" | "Opt10" | "Opt13" | "Opt16" | "Opt19" | "Opt25" | "Opt30" | "Opt40"));
    let host = crate::host::host().expect("D3D12 device");
    // SAFETY: plain device object creation. Each real host queue gets a
    // separate fence with independent signal values.
    let fences: [ID3D12Fence; 2] = std::array::from_fn(|_| unsafe {
        host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap()
    });
    let mut clocks = std::array::from_fn::<_, 2, _>(|queue| {
        host.queue_clock(queue).expect("initial clock calibration")
    });
    assert!(clocks.iter().all(|&(_, hz)| hz > 0));
    let mut last_tick = [0; 2];
    let mut queue_ids = [0; 2];
    for _ in 0..64 {
        if active() {
            break;
        }
        after_report(9100.0, 140.0, false);
    }
    assert!(active());

    for (window, count) in [PAGE - 1, PAGE, PAGE + 1, 2 * PAGE + 13]
        .into_iter()
        .enumerate()
    {
        let lists = std::array::from_fn::<_, 2, _>(|queue| {
            let list = host.new_list().unwrap();
            let phases = crate::cardzones::phases_requested();
            let split = count / 2;
            for n in 0..count {
                if phases && (n == 0 || n == split) {
                    crate::cardzones::title_records(if n == 0 { Some("phase 19: indirect lighting") } else { None });
                }
                let (key, label) = if n % 2 == 0 {
                    (1, SHADER[queue])
                } else {
                    (2, OTHER[queue])
                };
                mark(&list, key, || Cow::Borrowed(label));
            }
            list.close();
            list
        });
        let values = [window as u64 + 1, window as u64 + 11];
        for queue in [GRAPHICS, COMPUTE] {
            let identity = host
                .run_own_on_queue_for_test(queue, &lists[queue].list, &fences[queue], values[queue])
                .expect("submit list and signal its queue's fence");
            if window == 0 {
                queue_ids[queue] = identity;
            }
            assert_eq!(queue_ids[queue], identity);
        }
        assert_ne!(queue_ids[GRAPHICS], queue_ids[COMPUTE]);

        for queue in [GRAPHICS, COMPUTE] {
            wait_for_signal(&fences[queue], values[queue]);
            let list = &lists[queue];
            landed(queue, list, Sending::default());
            let marks = list.zones.marks();
            assert_eq!(marks.marks.len(), count);
            assert_eq!(marks.extra.len(), (count - 1) / PAGE);
            assert_eq!(marks.closed, count + 1);
            assert!(!marks.cut);
            let tick = |i| {
                // A full last page stores its closing timestamp in the extra
                // slot on that page instead of the start of a new page.
                let page = usize::min(i / PAGE, (count - 1) / PAGE);
                // SAFETY: the queue's own fence passed and the index is in
                // the resolved region of the still-mapped result page.
                unsafe { *marks.page(page).at.add(i - page * PAGE) }
            };
            let (first, last) = (tick(0), tick(count));
            assert!(first >= last_tick[queue] && last > first);
            assert!((1..=count).all(|i| tick(i) >= tick(i - 1)));
            last_tick[queue] = last;
            let data = SUMS[queue].lock().unwrap();
            let data = data.as_ref().expect("timestamp spans landed on this queue");
            if crate::cardzones::phases_requested() {
                let bins = data.phases.as_ref().expect("phase totals on this queue");
                let split = count / 2;
                assert_eq!(bins.sample(19), (split as u64, tick(split) - first));
                assert_eq!(bins.sample(0), ((count - split) as u64, last - tick(split)));
            } else {
                assert!(data.phases.is_none());
            }
            let data = &data.work;
            assert_eq!(data.len(), 2);
            assert_eq!(data[SHADER[queue]].stretches, count.div_ceil(2) as u64);
            assert_eq!(data[OTHER[queue]].stretches, (count / 2) as u64);
            let ticks: u64 = data.values().map(|sum| sum.ticks).sum();
            assert_eq!(
                ticks,
                last - first,
                "timestamp pages must cover the whole list"
            );
            let (card, hz) = host
                .queue_clock(queue)
                .expect("clock calibration after fence");
            assert_eq!(hz, clocks[queue].1);
            assert!(card >= clocks[queue].0);
            clocks[queue] = (card, hz);
            println!(
                "Opt07 dual queue verified window={} queue={queue} fence={} marks={count} pages={} ticks={ticks} hz={hz}",
                window + 1,
                values[queue],
                marks.extra.len() + 1
            );
        }
        assert_eq!(FULL.load(Ordering::Relaxed), 0);
        clock(140.0, [0.0; 6]);
        after_report(9100.0, 140.0, false);
        assert!(SUMS.iter().all(|slot| slot.lock().unwrap().is_none()));
        assert_eq!(active(), window + 1 < SAMPLE as usize);
    }
}

fn wait_for_signal(fence: &ID3D12Fence, value: u64) {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        // SAFETY: the live fence belongs to the queue that ran the list.
        let done = unsafe { fence.GetCompletedValue() };
        assert_ne!(done, u64::MAX, "D3D12 device removed");
        if done >= value {
            assert_eq!(
                done, value,
                "only this window's fence value should have been signalled"
            );
            return;
        }
        assert!(Instant::now() < until, "fence {value} timed out at {done}");
        std::thread::sleep(Duration::from_millis(1));
    }
}


#[test]
#[ignore = "run alone on RX 7900 XTX with standalone diagnostic capture"]
fn opt55_adaptive_on_hardware() {
    larp_core::logging::init();
    let host = crate::host::host().expect("D3D12 device");
    assert!(crate::opt55::enabled(48) && crate::opt55::enabled(54) && crate::opt55::diagnose());
    assert!(requested() && paged() && !active() && !times());
    // SAFETY: test fences are signalled on their respective real queues.
    let fences: [ID3D12Fence; 2] = std::array::from_fn(|_| unsafe {
        host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap()
    });
    for burst in 0..2 {
        for _ in 0..4 {
            after_report(9200., 135., false);
            assert!(!active());
        }
        for _ in 0..12 {
            super::present55(43_000);
        }
        assert!(active());
        for window in 0..3 {
            for queue in [GRAPHICS, COMPUTE] {
                let list = host.new_list().unwrap();
                crate::cardzones::title_records(Some("phase 19: indirect lighting"));
                for index in 0..64 {
                    let label = if index % 2 == 0 { SHADER[queue] } else { OTHER[queue] };
                    mark(&list, 1 + index % 2, || Cow::Borrowed(label));
                }
                list.close();
                let value = 1 + burst * 3 + window;
                host.run_own_on_queue_for_test(queue, &list.list, &fences[queue], value).unwrap();
                wait_for_signal(&fences[queue], value);
                landed(queue, &list, Sending::default());
                assert_eq!(list.zones.marks().marks.len(), 64);
            }
            clock(110., [0.; 6]);
            after_report(9600., 110., false);
            assert!(SUMS.iter().all(|slot|slot.lock().unwrap().is_none()));
            assert_eq!(active(), window != 2);
        }
    }
}

#[test]
#[ignore = "run alone on RX 7900 XTX with standalone benchmark settings"]
fn opt55_scoring_does_not_capture() {
    let _host = crate::host::host().expect("D3D12 device");
    assert!(crate::opt55::enabled(48) && !crate::opt55::diagnose());
    assert!(requested() && paged() && !times());
    for _ in 0..42 {
        after_report(11000., 110., false);
        assert!(!active());
    }
}

#[test]
#[ignore = "run alone on RX 7900 XTX with Opt60 diagnostic switches"]
fn opt60_late_capture_on_both_device_queues() {
    diagnostic_route(false);
}

#[test]
#[ignore = "run alone on RX 7900 XTX with Opt60, LARP_OPT66_LATE and LARP_OPT64_PHASES"]
fn opt66_quality_route_on_both_device_queues() {
    diagnostic_route(true);
}

fn diagnostic_route(quality: bool) {
    larp_core::logging::init();
    let host = crate::host::host().expect("D3D12 device");
    if quality { assert!(crate::cardzones::phases64()); }
    assert!(super::opt60::enabled() && crate::opt56::capture());
    assert!(requested() && paged() && !active() && !times());
    // SAFETY: each queue signals its own live test fence.
    let fences: [ID3D12Fence; 2] = std::array::from_fn(|_| unsafe {
        host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap()
    });
    let mut observed = Vec::new();
    let last = if quality { 84 } else { 55 };
    let mut epoch = 0;
    for report in 1..=last {
        // Synthetic CPU scope crossing one complete GPU sample. This
        // window must retain GPU timings but have no CPU attribution.
        let crossing = (quality && report == 37).then(|| {
            crate::opt57::waiting(crate::opt57::Wait::Resource)
        });
        if quality && matches!(report, 1 | 9 | 13) {
            epoch = crate::cardzones::opt66_context();
        }
        for _ in 0..125 {
            if quality {
                // Simulate the successful FSR recording callbacks. The
                // timestamped work below runs on the two device queues.
                let size = if (9..=12).contains(&report) { [2224, 1248] } else { [2560, 1440] };
                super::opt66::recorded(epoch, size, [3840, 2160]);
                super::opt66::present();
            }
            super::present55(40_000);
        }
        if active() {
            observed.push(report);
            // Alternate the two queues twice so their measured horizons
            // intersect. Private single-list fences are signalled uniquely.
            let visits = if quality { 4 } else { 2 };
            let mut previous = 0;
            let mut queued = [0; 2];
            for visit in 0..visits {
                // Exercise both timeline labels between real queue visits.
                // These are synthetic scopes, not PSO performance timings.
                if quality && visit == 2 && matches!(report, 24 | 25) {
                    let _scope = crate::opt57::pipeline(report == 24, report,
                        "123456789abcdef0123456789abcdef0");
                    std::thread::sleep(Duration::from_millis(1));
                }
                let queue = [GRAPHICS, COMPUTE][visit % 2];
                let list = host.new_list().unwrap();
                crate::cardzones::title_records(Some(if quality {
                    "phase 1: lighting"
                } else {
                    "phase 19: indirect lighting"
                }));
                for i in 0..16 {
                    mark(&list, 1 + i % 2, || Cow::Borrowed(SHADER[queue]));
                }
                list.close();
                let signal = report * 4 + visit as u64;
                let enter = crate::host::now_us();
                host.run_own_on_queue_for_test(queue, &list.list, &fences[queue], signal).unwrap();
                let returned = crate::host::now_us();
                if quality {
                    // Measure the actual test API. It has no submission lock.
                    let marks = crate::opt57::Marks { id: signal, ready: enter, ..Default::default() };
                    crate::opt62::call(crate::host::thread_id(), queue, marks,
                        previous, queued[queue], enter, returned, 0);
                    previous = returned;
                    queued[queue] = enter;
                }
                let before = crate::host::now_us();
                wait_for_signal(&fences[queue], signal);
                if quality { crate::opt62::wait(before, crate::host::now_us()); }
                landed(queue, &list, Sending::default());
                assert_eq!(list.zones.marks().marks.len(), 16);
            }
            clock(125., [0.; 6]);
        }
        after_report(9700., 125., false);
        drop(crossing);
        assert!(SUMS.iter().all(|s| s.lock().unwrap().is_none()));
    }
    if quality {
        // #9 drains the already-armed burst. #1 and #9-13 cannot count
        // toward the thresholds (valid #6, #17, #30, #68 on a quiet route).
        assert_eq!(observed, [8, 9, 24, 25, 37, 38, 75, 76]);
    } else {
        assert_eq!(observed, [4, 5, 16, 17, 25, 26, 43, 44]);
    }
    assert!(!active());
}
