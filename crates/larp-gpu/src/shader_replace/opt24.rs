//! Optional same-interface compute variants for the local RDNA 3 experiment.
//! These are compiler output, not manual replacements. Refuse them unless
//! both modules match the exact audited pair. The translator cache is untouched.
use super::HostShader;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::Ordering::Relaxed;

// Guest hash, BLAKE3 of translation, BLAKE3 of proven variant.
const PAIRS: &[(&str, &str, &str)] = &[
    (
        "11bbed94ee7a3243",
        "1183742e9c39107590e7686a485f9d3420daed352e3e10bed51ec843c6418cee",
        "ea9308429059a470809fc623e8f02febff39480e7e48028db313d25837cf6394",
    ),
    (
        "34fb51b8a0312e82",
        "1eab04a508fed1049fe4912201ee62e4171b137b387c77babff15f25ac3b8c68",
        "9d8095583ff7acbcd0cf5e73fc144d46c14018d612b42323d94df752469a74d3",
    ),
    (
        "8cb27ccf2d50c606",
        "8f1e6e3d4e38c97cc6838591574ab130f7807875b0f881afde35df7980e4fb6e",
        "5fc05499372ac8500e667e6c8aaba7f74ca18dd22660dad8e5145d0020984975",
    ),
    (
        "915ed81ea580a276",
        "b66106eb392673af02b05b359d18b5b97330983c700e1d4573b7d9f80e4d7762",
        "8ca245d724bf086dc128efc4cf23393d608f0ff9b35f54e6101da9c4aa97578b",
    ),
    (
        "940c2635dc1312f4",
        "a442d66d8498523fe545ec529133eff53881c72fb915d8e6f7ea1c275a33258e",
        "4ebe4a6ece47d475ea472849e8e331d49a596527971f24ca32d3aa64d9059627",
    ),
    (
        "fd46520032208bed",
        "f2b5dca262924e4a0f03306f139c2765a1a56e62bdfb19a07bfb933525e98c11",
        "e2e1477fe46d2cd23f44b295259a72b2f350b202bc2b3b619b4142c051aa123a",
    ),
];

struct Variant {
    key: &'static str,
    original: &'static str,
    path: PathBuf,
    dxil: Vec<u8>,
}

static ACTIVE: OnceLock<Vec<Variant>> = OnceLock::new();

pub(super) fn load(folder: &Path) {
    if std::env::var("LARP_OPT24_DXIL").as_deref() != Ok("1") {
        return;
    }
    ACTIVE.get_or_init(|| {
        let mut out = Vec::new();
        let native = std::env::var("LARP_NATIVE_SHADERS").unwrap_or_default();
        for &(key, original, expected) in PAIRS {
            if native.split_ascii_whitespace().any(|item| item == key) {
                continue;
            }
            let path = folder.join("opt24").join(format!("{key}.compute.dxil"));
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
                tracing::warn!(key, "Opt24 variant digest mismatch, using original");
            }
        }
        tracing::info!("Opt24 validated={} expected={}", out.len(), PAIRS.len());
        out
    });
}

pub(super) fn identify(hash: &mut blake3::Hasher) {
    if let Some(variants) = ACTIVE.get() {
        hash.update(b"opt24-rdna3-address-v1");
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
    let candidate = ACTIVE.get()?.iter().find(|v| v.key == key)?;
    if !matches_original(
        candidate,
        &host.dxil,
        larp_shader::emit::view_heap_limit(),
        larp_shader::emit::view_title_limit(),
    ) || !crate::host::host_if_initialized().is_some_and(|h| h.opt24_adapter())
    {
        tracing::info!("Opt24 original retained hash={key} (adapter, heap or DXIL mismatch)");
        return None;
    }
    host.dxil.clone_from(&candidate.dxil);
    super::REPLACED.fetch_add(1, Relaxed);
    tracing::info!("Opt24 active hash={key} metadata=preserved");
    Some(&candidate.path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt24_requires_original_code_and_both_matching_limits() {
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
