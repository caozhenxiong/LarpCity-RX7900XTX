//! Offline only. Replay a local pipeline catalog through the AMD translator and validate DXIL.
use larp_shader::emit::{self, host::Host, validator::Validator};
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let catalog = fs::read(args.next().ok_or("catalog")?)?;
    let dir = PathBuf::from(args.next().ok_or("output directory")?);
    let heap: u32 = args.next().ok_or("heap size")?.parse()?;
    assert!(matches!(heap, 1_000_000 | 2_097_152));
    let mut names = args.collect::<std::collections::BTreeSet<_>>();
    assert!(catalog.starts_with(b"VICPSHD1") && !names.is_empty());
    fs::create_dir_all(&dir)?;
    emit::set_host_amd(true);
    emit::set_host_max_wave(64);
    emit::set_view_heap_limit(heap - 1);
    emit::set_view_title_limit(heap - 2 - (1 << 17) - (1 << 18));
    let mut val = Validator::load(Validator::default_path().as_deref())?;
    let gpu = Host::new()?;
    let mut data = &catalog[8..];
    while !data.is_empty() && !names.is_empty() {
        let len = u32::from_le_bytes(data.get(..4).ok_or("length")?.try_into()?) as usize;
        let src = data.get(4..4 + len).ok_or("entry")?;
        data = &data[4 + len..];
        let key = blake3::hash(src).to_hex()[..16].to_string();
        if !names.remove(&key) {
            continue;
        }
        let shader = emit::translate(src)?;
        let mut checked = shader.dxil.clone();
        val.validate(&mut checked)?;
        assert_eq!(shader.stage, larp_shader::HwStage::Cs);
        let (_root, _pso) = gpu.compute_pipeline(&shader)?;
        println!(
            "{key} bytes={} root={} srv={:?} uav={:?} samplers={} half_views={:?} DXIL OK D3D12 OK",
            shader.dxil.len(),
            shader.user_data_dwords(),
            shader.root_srvs,
            shader.root_uavs,
            shader.static_samplers.len(),
            shader.half_views
        );
        fs::write(dir.join(format!("{key}.compute.dxil")), shader.dxil)?;
    }
    assert!(names.is_empty(), "missing {names:?}");
    Ok(())
}
