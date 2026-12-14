//! Independently gated RDNA 3 compute variants. These are compiler output,
//! not manual replacements. Refuse them unless both modules match the
//! exact audited pair. The translator cache is untouched.
use super::HostShader;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::Ordering::Relaxed;

// Guest hash, BLAKE3 of translation, BLAKE3 of proven variant.
type Pair = (&'static str, &'static str, &'static str);
const PAIRS: &[Pair] = include!("opt38/pairs.rs");
const HOT: &[Pair] = include!("opt38/pairs47.rs");
const PROFILED: &[Pair] = include!("opt38/pairs55.rs");

// Track both sides of an A/B even if no replacement was enabled or loaded.
pub(crate) fn tracked_hashes() -> impl Iterator<Item = (&'static str, u8)> {
    HOT.iter()
        .map(|p| (p.0, 47))
        .chain(PROFILED.iter().map(|p| (p.0, 55)))
}

struct Variant {
    key: &'static str,
    original: &'static str,
    path: PathBuf,
    dxil: Vec<u8>,
}

struct Catalog {
    number: u8,
    pairs: &'static [Pair],
    active: OnceLock<Vec<Variant>>,
}

static OPT38: Catalog = Catalog {
    number: 38,
    pairs: PAIRS,
    active: OnceLock::new(),
};
static OPT47: Catalog = Catalog {
    number: 47,
    pairs: HOT,
    active: OnceLock::new(),
};
static OPT55: Catalog = Catalog {
    number: 55,
    pairs: PROFILED,
    active: OnceLock::new(),
};

impl Catalog {
    fn load(&self, folder: &Path) {
        self.active.get_or_init(|| {
            let mut out = Vec::new();
            let native = std::env::var("LARP_NATIVE_SHADERS").unwrap_or_default();
            let dir = folder.join(format!("opt{}", self.number));
            for &(key, original, expected) in self.pairs {
                if native.split_ascii_whitespace().any(|item| item == key) {
                    continue;
                }
                let path = dir.join(format!("{key}.compute.dxil"));
                let Ok(dxil) = std::fs::read(&path) else {
                    continue;
                };
                if blake3::hash(&dxil).to_hex().as_str() == expected {
                    out.push(Variant {
                        key,
                        original,
                        path,
                        dxil,
                    });
                } else {
                    tracing::warn!(
                        key,
                        "Opt{} variant digest mismatch, using original",
                        self.number
                    );
                }
            }
            tracing::info!(
                "Opt{} validated={} expected={}",
                self.number,
                out.len(),
                self.pairs.len()
            );
            out
        });
    }

    fn find(&self, key: &str) -> Option<&Variant> {
        let active = self.active.get()?;
        let index = active.binary_search_by(|v| v.key.cmp(key)).ok()?;
        Some(&active[index])
    }

    fn identify(&self, hash: &mut blake3::Hasher, domain: &[u8]) {
        if let Some(variants) = self.active.get().filter(|v| !v.is_empty()) {
            hash.update(domain);
            for v in variants {
                hash.update(v.key.as_bytes());
                hash.update(v.original.as_bytes());
                hash.update(blake3::hash(&v.dxil).as_bytes());
            }
        }
    }
}

pub(super) fn load(folder: &Path) {
    if std::env::var("LARP_OPT38_DXIL").as_deref() == Ok("1") {
        OPT38.load(folder);
    }
    // Folder discovery runs before device creation in offline warmup.
    // Defer the adapter and runtime policy checks until shader selection.
    if crate::opt47::requested(47) {
        OPT47.load(folder);
    }
    if crate::opt55::requested(55) {
        OPT55.load(folder);
    }
}

pub(super) fn identify(hash: &mut blake3::Hasher) {
    OPT38.identify(hash, b"opt38-rdna3-address-v1");
    OPT47.identify(hash, b"opt47-rdna3-heavy-address-v1");
    OPT55.identify(hash, b"opt55-rdna3-ranked-address-v1");
}

fn matches_original(variant: &Variant, bytes: &[u8], heap: u32, title: u32) -> bool {
    heap == 999_999 && title == 606_782 && blake3::hash(bytes).to_hex().as_str() == variant.original
}

pub(super) fn apply(key: &str, stage: &str, host: &mut HostShader) -> Option<&'static Path> {
    if stage != "compute" {
        return None;
    }
    let (number, candidate) = if let Some(v) = OPT38.find(key) {
        (OPT38.number, v)
    } else if let Some(v) = OPT47.find(key) {
        if !crate::opt47::enabled(47) {
            return None;
        }
        (OPT47.number, v)
    } else {
        let v = OPT55.find(key)?;
        if !crate::opt55::enabled(55) {
            return None;
        }
        (OPT55.number, v)
    };
    if !matches_original(
        candidate,
        &host.dxil,
        larp_shader::emit::view_heap_limit(),
        larp_shader::emit::view_title_limit(),
    ) || !crate::host::host_if_initialized().is_some_and(|h| h.opt24_adapter())
    {
        tracing::info!("Opt{number} original retained hash={key} (adapter, heap or DXIL mismatch)");
        return None;
    }
    host.dxil.clone_from(&candidate.dxil);
    super::REPLACED.fetch_add(1, Relaxed);
    tracing::info!("Opt{number} active hash={key} metadata=preserved");
    Some(&candidate.path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_table(pairs: &[Pair]) {
        assert!(!pairs.is_empty());
        assert!(pairs.windows(2).all(|v| v[0].0 < v[1].0));
        for &(key, before, after) in pairs {
            assert_eq!(key.len(), 16);
            assert!(key.bytes().all(|b| b.is_ascii_hexdigit()));
            assert_ne!(before, after);
            assert!(blake3::Hash::from_hex(before).is_ok());
            assert!(blake3::Hash::from_hex(after).is_ok());
        }
    }

    #[test]
    fn opt38_table_sorted_and_valid() {
        valid_table(PAIRS);
    }

    #[test]
    fn opt47_heavy_variants_do_not_override_opt38() {
        valid_table(HOT);
        for &(key, _, _) in HOT {
            assert!(PAIRS.binary_search_by_key(&key, |v| v.0).is_err());
        }
    }

    #[test]
    fn opt55_profiled_variants_and_tracking_are_disjoint() {
        valid_table(PROFILED);
        let keys: std::collections::HashSet<_> = tracked_hashes().map(|(key, _)| key).collect();
        assert_eq!(keys.len(), HOT.len() + PROFILED.len());
        assert!(
            keys.iter()
                .all(|key| PAIRS.binary_search_by_key(key, |v| v.0).is_err())
        );
    }

    #[test]
    fn opt47_missing_variants_do_not_invalidate_warm_manifest() {
        let catalog = Catalog {
            number: 47,
            pairs: HOT,
            active: OnceLock::new(),
        };
        let mut hash = blake3::Hasher::new();
        let before = hash.finalize();
        catalog.identify(&mut hash, b"test");
        assert_eq!(before, hash.finalize());
        catalog.active.get_or_init(Vec::new);
        catalog.identify(&mut hash, b"test");
        assert_eq!(before, hash.finalize());
        assert!(catalog.find(HOT[0].0).is_none());
    }

    #[test]
    fn opt38_requires_original_code_and_both_matching_limits() {
        let v = Variant {
            key: "test",
            original: "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
            path: PathBuf::new(),
            dxil: vec![],
        };
        assert!(matches_original(&v, b"", 999999, 606782));
        assert!(!matches_original(&v, b"a", 999999, 606782));
        assert!(!matches_original(&v, b"", 2097151, 606782));
        assert!(!matches_original(&v, b"", 999999, 0));
    }
}
