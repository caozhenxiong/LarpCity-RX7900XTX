/// Two waits for the same monotonically increasing fence, with no queue
/// work between them, need only the greater value. Keep the first reason on ties.
pub(super) fn furthest_wait(first: (u64, usize), second: (u64, usize)) -> (u64, usize) {
    if second.0 > first.0 { second } else { first }
}

/// Returns whether a wait was enqueued. A completed value and a wait
/// already ordered on this queue are both sufficient for its later work.
pub(super) fn queue_wait<E>(
    covered: &mut u64,
    value: u64,
    completed: impl FnOnce() -> u64,
    enqueue: impl FnOnce() -> Result<(), E>,
) -> Result<bool, E> {
    if value <= *covered {
        return Ok(false);
    }
    let enqueue_needed = completed() < value;
    if enqueue_needed {
        enqueue()?;
    }
    *covered = value;
    Ok(enqueue_needed)
}

/// Signal after each distinct list boundary. Preserve one returned mark
/// per guest write group, even when no host commands separate two groups.
/// The first boundary must signal even when it is zero: earlier queue work
/// may include waits or uploads outside `lists`.
pub(super) fn signal_group_boundaries<E>(
    ends: &[usize],
    mut signal: impl FnMut(usize, usize) -> Result<u64, E>,
) -> Result<(Vec<u64>, usize), E> {
    let mut marks = Vec::with_capacity(ends.len());
    let mut start = 0;
    for &end in ends {
        if end == start
            && let Some(&mark) = marks.last()
        {
            crate::cardzones::sample::saved(crate::cardzones::sample::Saved::Signal);
            marks.push(mark);
        } else {
            debug_assert!(end >= start);
            marks.push(signal(start, end)?);
            start = end;
        }
    }
    Ok((marks, start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greatest_fence_value_covers_each_required_wait() {
        let cases = [
            ((0, 0), (0, 1)),
            ((3, 0), (9, 1)),
            ((9, 0), (3, 1)),
            ((3, 0), (3, 1)),
        ];
        for (first, second) in cases {
            let result = furthest_wait(first, second);
            for completed in 0..=10 {
                assert_eq!(
                    completed >= first.0 && completed >= second.0,
                    completed >= result.0
                );
            }
            if first.0 == second.0 {
                assert_eq!(result, first);
            }
        }
    }

    #[test]
    fn fence_watermark_is_reused_only_after_completion_or_successful_wait() {
        let mut covered = 0;
        assert_eq!(
            queue_wait(
                &mut covered,
                4,
                || 4,
                || -> Result<(), ()> { panic!("already completed") }
            ),
            Ok(false),
        );
        assert_eq!(covered, 4);
        assert_eq!(
            queue_wait(
                &mut covered,
                4,
                || panic!("already covered"),
                || Ok::<_, ()>(())
            ),
            Ok(false)
        );
        assert_eq!(queue_wait(&mut covered, 7, || 5, || Err(())), Err(()));
        assert_eq!(covered, 4);
        assert_eq!(
            queue_wait(&mut covered, 7, || 5, || Ok::<_, ()>(())),
            Ok(true)
        );
        assert_eq!(covered, 7);
        assert_eq!(
            queue_wait(
                &mut covered,
                6,
                || panic!("already ordered"),
                || Ok::<_, ()>(())
            ),
            Ok(false)
        );
        assert_eq!(
            queue_wait(&mut covered, 8, || 7, || Ok::<_, ()>(())),
            Ok(true)
        );
    }

    #[test]
    fn identical_boundaries_share_signals_without_losing_any_guest_mark() {
        let mut calls = Vec::new();
        let ends = [0, 0, 2, 2, 3, 5, 5];
        let (marks, last) = signal_group_boundaries(&ends, |start, end| {
            calls.push((start, end));
            Ok::<_, ()>(100 + calls.len() as u64)
        })
        .unwrap();
        assert_eq!(calls, [(0, 0), (0, 2), (2, 3), (3, 5)]);
        assert_eq!(marks, [101, 101, 102, 102, 103, 104, 104]);
        assert_eq!(last, 5);
        assert_eq!(
            signal_group_boundaries(&[], |_, _| Err(())),
            Ok((Vec::new(), 0))
        );
        assert_eq!(
            signal_group_boundaries(&[1, 1, 2], |_, end| if end == 2 { Err(()) } else { Ok(1) }),
            Err(())
        );
    }
}
