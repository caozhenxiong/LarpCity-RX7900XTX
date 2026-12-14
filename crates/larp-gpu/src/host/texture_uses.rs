//! Cross-queue texture hazards. Index only writes and copy layout changes,
//! while retaining exact membership of every read. Each key is pushed at
//! most once per role even when many lists touch it.
use super::{FastMap, TexUse};

#[derive(Default)]
pub(super) struct TextureUses {
    all: FastMap<usize, TexUse>,
    written: Vec<usize>,
    moved: Vec<usize>,
}

impl TextureUses {
    pub(super) fn insert(&mut self, key: usize, flags: TexUse) {
        let u = self.all.entry(key).or_insert(TexUse {
            write: false,
            bracket: false,
        });
        if flags.write && !u.write {
            self.written.push(key);
            u.write = true;
        }
        if flags.bracket && !u.bracket {
            self.moved.push(key);
            u.bracket = true;
        }
    }

    #[cfg(test)]
    pub(super) fn get(&self, key: &usize) -> Option<&TexUse> {
        self.all.get(key)
    }

    pub(super) fn contains_key(&self, key: &usize) -> bool {
        self.all.contains_key(key)
    }

    pub(super) fn has_moves(&self) -> bool {
        !self.moved.is_empty()
    }

    // Return both the required order and the title-write diagnostic.
    // Sparse hazards: two directed lookups. Dense hazards: walk the
    // smaller side once. Read/read alone never establishes an order.
    pub(super) fn conflict(&self, other: &Self) -> (bool, bool) {
        let (a, b) = if self.all.len() <= other.all.len() {
            (self, other)
        } else {
            (other, self)
        };
        if a.all.is_empty() {
            return (false, false);
        }
        if a.written.len() + b.written.len() + a.moved.len() + b.moved.len() < a.all.len() {
            if a.written.iter().any(|k| b.contains_key(k))
                || b.written.iter().any(|k| a.contains_key(k))
            {
                return (true, true);
            }
            return (
                a.moved.iter().any(|k| b.contains_key(k))
                    || b.moved.iter().any(|k| a.contains_key(k)),
                false,
            );
        }
        let mut bracket = false;
        for (k, u) in &a.all {
            if let Some(v) = b.all.get(k) {
                if u.write || v.write {
                    return (true, true);
                }
                bracket |= u.bracket || v.bracket;
            }
        }
        (bracket, false)
    }

    // A partially ordered flight can still have a trailing copy-back.
    // Count moved textures unseen by the other side, even on a read-only
    // submission where a bindless descriptor could access them.
    pub(super) fn untracked(&self, other: &Self, include_writes: bool) -> u32 {
        self.moved
            .iter()
            .filter(|&k| (include_writes || !self.all[k].write) && !other.contains_key(k))
            .count() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{Touch, bracketed, meet, ranges_meet, touches, untold};
    #[test]
    fn all_access_pairs_match_full_scan_including_indirect_and_partial_fences() {
        // Base 5: absent, read, write, moved, written and moved.
        let build = |mut n: usize, padding: usize| {
            let mut t = Touch {
                from: 42,
                ..Touch::default()
            };
            for key in 0..3 {
                let state = n % 5;
                n /= 5;
                if state > 0 {
                    for _ in 0..2 {
                        t.textures.insert(
                            key,
                            TexUse {
                                write: false,
                                bracket: state >= 3,
                            },
                        );
                        t.textures.insert(
                            key,
                            TexUse {
                                write: state == 2 || state == 4,
                                bracket: false,
                            },
                        );
                    }
                }
            }
            for key in 4..4 + padding {
                t.textures.insert(
                    key,
                    TexUse {
                        write: false,
                        bracket: false,
                    },
                );
            }
            t
        };
        for pad in [0, 14] {
            let examples: Vec<_> = (0..125).map(|n| build(n, pad)).collect();
            for a in &examples {
                for b in &examples {
                    let mut order = false;
                    let mut writes = false;
                    for (key, u) in &a.textures.all {
                        if let Some(v) = b.textures.all.get(key) {
                            writes |= u.write || v.write;
                            order |= writes || u.bracket || v.bracket;
                        }
                    }
                    let actual = meet(a, b);
                    assert_eq!((actual.order, actual.textures), (order, writes));
                    let missed = |into: bool| {
                        a.textures
                            .all
                            .iter()
                            .filter(|(k, u)| {
                                u.bracket && (into || !u.write) && !b.textures.all.contains_key(*k)
                            })
                            .count() as u32
                    };
                    assert_eq!(untold(a, b), missed(false));
                    assert_eq!(bracketed(b, a, 42), missed(false));
                    assert_eq!(bracketed(b, a, 43), missed(true));
                }
            }
        }
    }

    #[test]
    fn joined_ranges_agree_with_original_queries() {
        let cases: Vec<_> = (0..65)
            .map(|seed| {
                crate::shadow::joined(
                    (0..seed)
                        .map(|i| {
                            let n = (i * 37 + seed * seed) % 801;
                            (n, n + (seed + i) % 7)
                        })
                        .collect(),
                )
            })
            .collect();
        for a in &cases {
            for b in &cases {
                assert_eq!(ranges_meet(a, b), b.iter().any(|&(x, y)| touches(a, x, y)));
            }
        }
        assert!(!ranges_meet(&[(0, 3)], &[(3, 8)]));
        assert!(ranges_meet(&[(0, 3)], &[(2, 4)]));
    }
}
