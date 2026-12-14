"""Build a private, test-only Opt24 shader compiler from the local translator."""
from collections import defaultdict
from pathlib import Path
import csv, os, shutil, subprocess

here=Path(__file__).resolve().parent
root=here.parents[2]
work=here/'.private'
install=root.parent/'LarpCity-RX7900XTX-Opt19'
output=work/'exports'
source=install/'cache/pipelines/created-shaders.bin'
old=root/'rx7900xtx/local/opt19/final.csv'
def read(path):
    with path.open(encoding='utf-8-sig') as fp:
        return list(csv.DictReader(fp))
def change(path,before,after):
    s=path.read_text(encoding='utf8')
    assert s.count(before)==1,(path,before)
    path.write_text(s.replace(before,after),encoding='utf8')
def setup():
    import re
    work.mkdir(exist_ok=True)
    if output.exists() or (work / "approved").exists():
        raise RuntimeError("Use a fresh private directory for a new run.")
    for name in ['larp-shader','larp-tracy']:
        sub=Path('crates')/name
        shutil.copytree(root/sub,work/sub,dirs_exist_ok=True)
    for name in ['Cargo.toml','Cargo.lock']:
        shutil.copy2(root/name,work/name)
    change(work/'Cargo.toml','members = ["crates/*", "apps/*"]','members = ["crates/*"]')
    cost=defaultdict(float)
    windows=defaultdict(set)
    stages={}
    for r in read(install/'logs/play-Opt19.gpu.csv'):
        h=r['shader']
        assert re.fullmatch("[a-f0-9]{16}",h)
        stages[h]=r['stage']
        cost[h]+=float(r['msPerFrame'])*int(r['frames'])
        windows[h].add(r['window'])
    cache=defaultdict(list)
    for r in read(old):
        cache[r['id'][:16]].append(r)
    keys=[]
    for h in sorted(cost,key=cost.get,reverse=True):
        if len(windows[h])<4 or stages[h] not in ('compute','pixel') or len(cache[h])!=1:continue
        if any(install.glob(f'bin/shader-replace/**/{h}.*')):continue
        if h in ['39f0e9aeb156a61c','2dc364df5d3278b8','60aa3af524b8e3d4','59b1ba494f18c894','6318f669e4f17d65','8bbcbda6008eaa37']:continue
        keys.append(h)
        if len(keys)>=36: break
    bit=work/'crates/larp-shader/src/emit/bitcode'
    change(bit/'opt10.rs','fn selected(hash: u64) -> bool {','fn selected(hash: u64) -> bool {\n    #[cfg(test)] if super::opt_profile::extra(8) { return true; }')
    change(bit/'opt09.rs','pub(crate) fn selected(key: u64) -> bool {','pub(crate) fn selected(key: u64) -> bool {\n    #[cfg(test)] if super::opt_profile::extra(16) { return true; }')
    sourcefile=bit/'opt_profile.rs'
    text=sourcefile.read_text(encoding='utf8')
    text=text[:text.index('    let mut targets = HashSet::from([')]+'''    let mut targets = HashSet::from([\n'''+''.join(f'        "{h}",\n' for h in keys)+text[text.index('    ]);\n    let other'):]
    text=text[:text.index('        for (variant, flags) in [')]+'''        for (variant, flags) in [
            ("shipping", None),
            ("integer", Some(8)),
            ("legacy", Some(8 | LEGACY)),
            ("dual", Some(8 | LEGACY | PRESSURE)),
            ("address", Some(16)),
            ("combined", Some(16 | 8 | LEGACY | PRESSURE)),
        ] {
            if matches!(variant, "address" | "combined") && !crate::Container::parse(blob).unwrap()
                .part(crate::FourCC::DXIL).is_some_and(|p| opt09::compute_header(p.data)) { continue; }
'''+text[text.index('            EXPERIMENT.set(flags);'):]
    text+='\n#[cfg(test)] pub(super) fn extra(flag:u8)->bool { EXPERIMENT.get().is_some_and(|f| f & flag != 0) }\n'
    sourcefile.write_text(text, encoding='utf8')
    print('targets',len(keys),keys,flush=True)
def run():
    env=dict(os.environ,RX_VARIANT_OUT=str(output),RX_VARIANT_CATALOG=str(source))
    with (work/"build.log").open("w",encoding="utf8") as logfile:
        subprocess.run(['cargo','test','--manifest-path',str(work/'Cargo.toml'),'--offline','-p','larp-shader','--lib','opt16_export_variants','--','--ignored','--nocapture','--test-threads=1'],env=env,stdout=logfile,stderr=subprocess.STDOUT,check=True)
if __name__=='__main__':
    if not __debug__: raise RuntimeError("Do not disable assertions")
    setup()
    run()
