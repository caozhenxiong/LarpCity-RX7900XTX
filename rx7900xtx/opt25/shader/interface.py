"""Generate full runtime hashes and inspect the interface for each changed translation."""
from prepare import work,root,here,output,source,read
import subprocess,csv,os
def run():
    test_src=work/'crates/larp-shader/src/emit/bitcode/opt_profile.rs'
    head=test_src.read_text(encoding='utf8').split('// Opt24 checks')[0]
    test_src.write_text(head+'''// Opt24 checks
#[test]
#[ignore = "reads a local catalog"]
fn opt24_interface() {
    use std::{collections::BTreeSet,fs,path::PathBuf};
    let out=PathBuf::from(std::env::var_os("RX_VARIANT_OUT").unwrap());
    let catalog=fs::read(std::env::var_os("RX_VARIANT_CATALOG").unwrap()).unwrap();
    let mut list=&catalog[8..];
    emit::set_host_amd(true);
    emit::set_host_max_wave(64);
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);
    let dll=emit::validator::Validator::default_path().unwrap();
    println!("Validator {dll:?}");
    let mut validator=emit::validator::Validator::load(Some(&dll)).unwrap();
    while !list.is_empty() {
        let n=u32::from_le_bytes(list[..4].try_into().unwrap()) as usize;
        let input=&list[4..4+n];
        list=&list[4+n..];
        let hex=blake3::hash(input).to_hex();
        let h=&hex[..16];
        let dest=out.join("approved").join(format!("{h}.compute.dxil"));
        if !dest.exists() {continue;}
        let mut sh=emit::translate(input).unwrap();
        let mut code=std::mem::take(&mut sh.dxil);
        assert_eq!(code,fs::read(out.join("exports/shipping").join(format!("{h}.Cs.dxil"))).unwrap());
        EXPERIMENT.set(Some(16));
        let mut candidate=emit::translate(input).unwrap();
        EXPERIMENT.set(None);
        let mut result=std::mem::take(&mut candidate.dxil);
        assert_eq!(result,fs::read(dest).unwrap());
        assert_eq!(format!("{candidate:?}"),format!("{sh:?}"));
        validator.validate(&mut code.clone()).unwrap();
        validator.validate(&mut result.clone()).unwrap();
        let src=blake3::hash(&code);
        let after=blake3::hash(&result);
        let fixed=emit::container_digest(&result);
        result[4..20].copy_from_slice(&fixed);
        let fixed=emit::container_digest(&code);
        code[4..20].copy_from_slice(&fixed);
        let slots=sh.user_data.iter().filter(|u| u.root==crate::RootType::Table).map(|u|(u.slot,emit::EVERY_ENTRY)).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
        println!("OPT24,{h},{src},{after},{},{},{},{},{},{},{}",blake3::hash(&code),blake3::hash(&result),sh.half_views.len(),sh.half_accesses,sh.lds_meetings[0],sh.lds_meetings[1],sh.slot_views==slots);
        fs::create_dir_all(out.join("input")).unwrap();
        fs::write(out.join("input").join(format!("{h}.dxbc")),input).unwrap();
    }
}
''',encoding='utf8')
    env=dict(os.environ,RX_VARIANT_OUT=str(work),RX_VARIANT_CATALOG=str(source))
    log=work/'interface.log'
    with log.open('w', encoding='utf8') as f:
        subprocess.run(['cargo','test','--manifest-path',str(work/'Cargo.toml'),'--offline','-p','larp-shader','--lib','opt24_interface','--','--ignored','--nocapture','--test-threads=1'],env=env,stdout=f,stderr=subprocess.STDOUT,check=True)
    rows=[line.split('OPT24,')[1].split(',')for line in log.read_text(encoding='utf8').splitlines() if 'OPT24,'in line]
    allowed={r['file'][:16]for r in read(here/'selection.csv')if r['status']=='approved'}
    assert {r[0]for r in rows}==allowed and len(rows)==len(allowed)
    with (here/'runtime.csv').open('w',encoding='ascii',newline='') as f:
        w=csv.writer(f);w.writerow(['key','original_blake3','replacement_blake3','original_fixed_blake3','replacement_fixed_blake3','half_views','half_accesses','lds0','lds1','same_slots'])
        w.writerows(sorted(rows))
if __name__=='__main__':
    if not __debug__:raise RuntimeError('Do not disable assertions')
    run()
