"""Opt38. Isolated, offline translation of the actual ranked compute programs.

The regular translator and the live shader cache are not modified. Always use
a fresh ignored working directory. The candidate adds only the existing,
bounded Opt09 raw-address pass and runs only dead-code elimination after it.
"""
from collections import defaultdict,Counter
from pathlib import Path
import csv, os, re, shutil, subprocess

here=Path(__file__).resolve().parent
root=here.parents[2]
work=root/'rx7900xtx/local/opt40/shader'
install=root.parent/'LarpCity-RX7900XTX-Opt30'
output=work/'exports'
source=install/'cache/pipelines/created-shaders.bin'
old=root/'rx7900xtx/local/opt19/final.csv'

def read(path):
    with path.open(encoding='utf-8-sig') as f: return list(csv.DictReader(f))

def save(path,rows):
    with path.open('w',encoding='utf-8',newline='') as f:
        w=csv.DictWriter(f,fieldnames=list(rows[0]))
        w.writeheader()
        w.writerows(rows)

def select():
    protected={'39f0e9aeb156a61c','2dc364df5d3278b8','8bbcbda6008eaa37'}
    protected.update(row['shader'] for row in read(install/'checks/validation/compute.csv'))
    seen=Counter(row['id'][:16] for row in read(old))
    costs=defaultdict(Counter)
    windows=defaultdict(set)
    sizes={}
    for num,src in [(30,install/'logs/play-Opt30.gpu.csv'),(25,install/'checks/reference-Opt25.gpu.csv')]:
        for row in read(src):
            if row['transition']!='false' or row['stage']!='compute':continue
            assert all(row[col]=='0' for col in ('missedMarksAllQueues','allocationFailures','lostIntervals'))
            h=row['shader']
            assert re.fullmatch('[0-9a-f]{16}',h)
            key=num,row['window']
            windows[h].add(key)
            assert sizes.setdefault(key,int(row['frames']))==int(row['frames'])
            costs[h][num]+=float(row['msPerFrame'])*sizes[key]
    assert sum(n for (v,w),n in sizes.items() if v==30)>0
    rows=[]
    selected=[]
    for h in sorted(costs,key=lambda key:-sum(costs[key].values())):
        reason=('protected' if h in protected else
                'manual_or_opt24' if any(install.glob(f'bin/shader-replace/**/{h}.*')) else
                'missing_or_ambiguous' if seen[h]!=1 else 'test')
        if reason=='test': selected.append(h)
        rows.append(dict(shader=h,decision=reason,windows=len(windows[h]),
                     ranked_ms_per_frame_25=costs[h][25]/sum(n for (v,w),n in sizes.items() if v==25),
                     ranked_ms_per_frame_30=costs[h][30]/sum(n for (v,w),n in sizes.items() if v==30)))
    save(work/'rank.csv',rows)
    return selected

def change(path,before,after):
    text=path.read_text(encoding='utf-8')
    assert text.count(before)==1
    path.write_text(text.replace(before,after),encoding='utf-8')

def setup():
    work.mkdir(exist_ok=True,parents=True)
    if (work/'crates').exists() or output.exists():raise RuntimeError('Use fresh private directory.')
    keys=select()
    for name in ['larp-shader','larp-tracy']:
        sub=Path('crates')/name
        shutil.copytree(root/sub,work/sub)
    for name in ['Cargo.toml','Cargo.lock']:shutil.copy2(root/name,work/name)
    change(work/'Cargo.toml','members = ["crates/*", "apps/*"]','members = ["crates/*"]')
    emit=work/'crates/larp-shader/src/emit'
    shader=emit/'shader.rs'
    insert='super::bitcode::opt_profile::finish(&mut self.m, passes);'
    change(shader,insert,insert+"""
            #[cfg(test)]
            if super::bitcode::opt_profile::address_only() && self.m.opt09_raw_addresses() != 0 {
                self.m.optimise(super::bitcode::opt::DEAD);
            }""")
    path=emit/'bitcode/opt_profile.rs'
    text=path.read_text(encoding='utf-8')
    text=text.replace('if let Some(flags) = EXPERIMENT.get() {','if let Some(flags) = EXPERIMENT.get().filter(|f| *f != 16) {')
    text=text[:text.index('    let mut targets = HashSet::from([')]+'    let mut targets = HashSet::from([\n'+''.join(f'        "{h}",\n' for h in keys)+text[text.index('    ]);\n    let other'):]
    text=text[:text.index('        for (variant, flags) in [')]+"""        for (variant, flags) in [("shipping",None),("address",Some(16))] {
            assert!(crate::Container::parse(blob).unwrap().part(crate::FourCC::DXIL)
                .is_some_and(|p| opt09::compute_header(p.data)));
"""+text[text.index('            EXPERIMENT.set(flags);'):]
    text+='\n#[cfg(test)] pub(crate) fn address_only()->bool { EXPERIMENT.get()==Some(16) }\n'
    path.write_text(text,encoding='utf-8')
    print('compute candidates',len(keys),flush=True)

def run():
    env=dict(os.environ,CARGO_TARGET_DIR=str(work/'target'),RX_VARIANT_OUT=str(output),RX_VARIANT_CATALOG=str(source))
    with (work/'build.log').open('w',encoding='utf-8') as f:
        subprocess.run(['cargo','test','--manifest-path',str(work/'Cargo.toml'),'--offline','-p','larp-shader','--lib','opt16_export_variants','--','--ignored','--nocapture','--test-threads=1'],env=env,stdout=f,stderr=subprocess.STDOUT,check=True)
if __name__=='__main__':
    if not __debug__:raise RuntimeError('Assertions required')
    setup()
    run()
