//! Opt38. Independently gated, additional RDNA 3 compute variants.
//! These are compiler output, not manual replacements. Refuse them unless
//! both modules match the exact audited pair. The translator cache is untouched.
use super::HostShader;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::Ordering::Relaxed;

// Guest hash, BLAKE3 of translation, BLAKE3 of proven variant.
const PAIRS: &[(&str, &str, &str)] = include!("opt38/pairs.rs");

struct Variant {
    key: &'static str,
    original: &'static str,
    path: PathBuf,
    dxil: Vec<u8>,
}

static ACTIVE: OnceLock<Vec<Variant>> = OnceLock::new();

pub(super) fn load(folder: &Path) {
    if std::env::var("LARP_OPT38_DXIL").as_deref() != Ok("1") {
        return;
    }
    ACTIVE.get_or_init(|| {
        let mut out = Vec::new();
        let native = std::env::var("LARP_NATIVE_SHADERS").unwrap_or_default();
        for &(key, original, expected) in PAIRS {
            if native.split_ascii_whitespace().any(|item| item == key) {
                continue;
            }
            let path = folder.join("opt38").join(format!("{key}.compute.dxil"));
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
                tracing::warn!(key, "Opt38 variant digest mismatch, using original");
            }
        }
        tracing::info!("Opt38 validated={} expected={}", out.len(), PAIRS.len());
        out
    });
}

pub(super) fn identify(hash: &mut blake3::Hasher) {
    if let Some(variants) = ACTIVE.get().filter(|v| !v.is_empty()) {
        hash.update(b"opt38-rdna3-address-v1");
        for v in variants {
            hash.update(v.key.as_bytes());
            hash.update(v.original.as_bytes());
            hash.update(blake3::hash(&v.dxil).as_bytes());
        }
    }
}

fn matches_original(variant: &Variant, bytes: &[u8], heap: u32, title: u32) -> bool {
    heap == 999_999 && title == 606_782 && blake3::hash(bytes).to_hex().as_str() == variant.original
}

pub(super) fn apply(key: &str, stage: &str, host: &mut HostShader) -> Option<&'static Path> {
    if stage != "compute" {
        return None;
    }
    let active = ACTIVE.get()?;
    let index = active.binary_search_by(|v| v.key.cmp(key)).ok()?;
    let candidate = &active[index];
    if !matches_original(
        candidate,
        &host.dxil,
        larp_shader::emit::view_heap_limit(),
        larp_shader::emit::view_title_limit(),
    ) || !crate::host::host_if_initialized().is_some_and(|h| h.opt24_adapter())
    {
        tracing::info!("Opt38 original retained hash={key} (adapter, heap or DXIL mismatch)");
        return None;
    }
    host.dxil.clone_from(&candidate.dxil);
    super::REPLACED.fetch_add(1, Relaxed);
    tracing::info!("Opt38 active hash={key} metadata=preserved");
    Some(&candidate.path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt38_table_sorted_and_valid() {
        assert!(!PAIRS.is_empty());
        assert!(PAIRS.windows(2).all(|v| v[0].0 < v[1].0));
        for &(key, before, after) in PAIRS {
            assert_eq!(key.len(), 16);
            assert!(key.bytes().all(|b| b.is_ascii_hexdigit()));
            assert_ne!(before, after);
            assert!(blake3::Hash::from_hex(before).is_ok());
            assert!(blake3::Hash::from_hex(after).is_ok());
        }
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
