"""Collect AMD statistics and require the exact Opt19 baseline digest."""
from hashlib import sha256
from prepare import root,work,output,read,old,here
import csv,re,runpy
if not __debug__: raise RuntimeError("Do not disable assertions")
read_run=runpy.run_path(str(root/'rx7900xtx/opt13/amd/Report-Isa.py'))['read_run']
digests={(m[1],m[2]):m[3] for m in re.finditer(r'(shipping|legacy|integer|address|dual|combined) ([a-f0-9]{16}).*? (?:Cs|Ps) [0-9]+ ([a-f0-9]{64})', (work/'build.log').read_text(encoding='utf-8-sig'))}
known={r['id']:r['dxil']for r in read(old)}
rows=[]
for pairs in sorted(work.glob('rga-*')):
    variant=pairs.name[4:]
    for s in sorted(pairs.glob('*.*s')):
        stage={'.Cs':'comp','.Ps':'pixel'}[s.suffix]
        h=s.stem
        assert known[h+'-0']==digests['shipping',h]
        try:
            a,b=[read_run(s/i,stage)for i in ('base','changed')]
        except ValueError as exp:
            raise RuntimeError(f"Incomplete pair {s.name} {variant}") from exp
        row=dict(shader=s.name,variant=variant)
        for name in ('target','wave','isa_bytes','vgpr','sgpr','scratch_bytes','lds_bytes','static_scratch_ops','static_readfirstlane_ops','machine_sha256'):
            row['old_'+name]=a[name];row['new_'+name]=b[name]
        for v in ['shipping',variant]:
            blob=output/v/(s.name+'.dxil')
            row['before_sha256'if v=='shipping'else 'after_sha256']=sha256(blob.read_bytes()).hexdigest()
        rows.append(row)
        print(s.name[:4],variant,*(f'{a[k]}->{b[k]}' if a[k]!=b[k] else a[k] for k in ('wave','isa_bytes','vgpr','sgpr','scratch_bytes','static_readfirstlane_ops')))
if rows:
    with (here/'pairs.csv').open('w',newline='',encoding='ascii') as f:
        w=csv.DictWriter(f,fieldnames=list(rows[0]))
        w.writeheader();w.writerows(rows)
