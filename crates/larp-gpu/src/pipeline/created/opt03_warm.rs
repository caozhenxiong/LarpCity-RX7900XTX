//! Offline replay of the copied AMD shader catalog. This uses the real cache
//! converter, never copies entries between keys and never writes a PSO.
use super::*;
use crate::shader_cache;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
#[ignore = "requires an isolated Opt03 cache and the RX 7900 XTX host profile"]
fn warm_opt03_catalog() {
    let root =
        std::path::PathBuf::from(std::env::var_os("OPT03_CACHE_ROOT").expect("cache directory"));
    let pipeline = root.join("pipelines");
    let dir = root.join("shaders");
    assert!(dir.is_dir() && pipeline.is_dir());
    let catalog = container_bytes_in(&pipeline).unwrap();
    let records = list_bytes_in(&pipeline).unwrap();
    let quads = try_read_key_file(&pipeline, QUADS_FILE).unwrap();
    let mut pixels = HashSet::new();
    let mut graphics = GraphicsStates::default();
    let end = visit_listed(&records, |r| {
        if quads.contains(&r.key_cached(&mut graphics)) {
            for &(stage, key) in r.shaders() {
                if stage == "pixel" {
                    pixels.insert(key);
                }
            }
        }
    });
    assert_eq!(end, records.len() as u64);
    let mut jobs = Vec::new();
    let end = visit_shaders(&catalog, |hash, src| {
        let key = short_hash(hash);
        jobs.push((key, src, false));
        if pixels.contains(&key) {
            jobs.push((key, src, true));
        }
    });
    assert_eq!(end, catalog.len() as u64);
    assert!(!jobs.is_empty());
    larp_shader::emit::set_host_amd(true);
    larp_shader::emit::set_host_max_wave(64);
    crate::descriptor::translate_as_host(999_999);
    assert!(larp_shader::emit::opt03_device());
    shader_cache::use_shader_cache(dir);
    let next = AtomicUsize::new(0);
    let unsupported = AtomicUsize::new(0);
    let start = std::time::Instant::now();
    println!(
        "{} entries including {} quad variants",
        jobs.len(),
        pixels.len()
    );
    // Opt05: compare two conversions of the exact same catalog without
    // persisting blobs or moving any entries across translator identities.
    let report = std::env::var_os("RX_SHADER_REPORT");
    let baseline = std::env::var_os("RX_SHADER_BASELINE").map(|file| {
        let mut entries = std::collections::HashMap::new();
        for row in std::fs::read_to_string(file).unwrap().lines().skip(1) {
            let fields: Vec<_> = row.split(',').collect();
            assert_eq!(fields.len(), 5);
            entries.insert(
                fields[0].to_owned(),
                (fields[3].to_owned(), fields[4].to_owned()),
            );
        }
        entries
    });
    let rows = std::sync::Mutex::new(Vec::new());
    let checked = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                use larp_shader::emit::validator::Validator;
                let mut validator = baseline
                    .as_ref()
                    .map(|_| Validator::load(Validator::default_path().as_deref()).unwrap());
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&(hash, container, quad)) = jobs.get(i) else {
                        break;
                    };
                    let result = if quad {
                        shader_cache::host_shader_quad_masked(container)
                    } else {
                        shader_cache::host_shader(container)
                    };
                    match result {
                        Err(e) => {
                            unsupported.fetch_add(1, Ordering::Relaxed);
                            println!("not cached {hash:016x} quad={quad} {e}");
                        }
                        Ok(mut s) => {
                            if report.is_some() || baseline.is_some() {
                                let id = format!("{hash:016x}-{}", u8::from(quad));
                                let mut bytes = std::mem::take(&mut s.dxil);
                                let code = blake3::hash(&bytes).to_hex().to_string();
                                let interface = blake3::hash(format!("{s:?}").as_bytes())
                                    .to_hex()
                                    .to_string();
                                if let Some(old) = &baseline {
                                    let (old_code, old_interface) = &old[&id];
                                    assert_eq!(old_interface, &interface, "binding change {id}");
                                    if old_code != &code {
                                        validator
                                            .as_mut()
                                            .unwrap()
                                            .validate(&mut bytes)
                                            .unwrap_or_else(|e| panic!("DXIL {id}: {e}"));
                                        checked.fetch_add(1, Ordering::Relaxed);
                                    }
                                }
                                rows.lock().unwrap().push(format!(
                                    "{id},{:?},{},{code},{interface}",
                                    s.stage,
                                    bytes.len()
                                ));
                            }
                            if !quad
                                && s.stage == larp_shader::HwStage::Cs
                                && !s.half_views.is_empty()
                                && hash == 0xf8425d3c03df62a0
                            {
                                println!("retained typed views {hash:016x} {:?}", s.half_views);
                            }
                        }
                    }
                    if i % 2000 == 0 {
                        println!(
                            "index {i}, hit/miss {:?}, {:.2}s",
                            shader_cache::counts(),
                            start.elapsed().as_secs_f64()
                        );
                    }
                }
            });
        }
    });
    let mut rows = rows.into_inner().unwrap();
    if let Some(old) = &baseline {
        assert_eq!(old.len(), rows.len());
        println!(
            "Matched {} interfaces, validated {} changed DXIL containers",
            rows.len(),
            checked.load(Ordering::Relaxed)
        );
    }
    if let Some(path) = report {
        rows.sort_unstable();
        let output = format!("id,stage,bytes,dxil,interface\n{}\n", rows.join("\n"));
        std::fs::write(path, output).unwrap();
    }
    let (hits, misses) = shader_cache::counts();
    let errors = unsupported.load(Ordering::Relaxed);
    println!(
        "catalog jobs={} hits={hits} misses={misses} unsupported={errors} elapsed={:.2}s",
        jobs.len(),
        start.elapsed().as_secs_f64()
    );
    assert_eq!((hits + misses) as usize + errors, jobs.len());
}
