"""Approve only exact, proven-in-range raw-load guard elision.

Run under normal Python 3 (no -O). All other transforms remain offline.
The canonicalizer does not rewrite any other operator or relax floating point.
"""
from bisect import bisect_left
from hashlib import sha256
from prepare import install, output, work, here, root, read
import csv, difflib, re, struct, subprocess

CAP=0x7fffffc0
UINT=0xffffffff
SSA=re.compile(r'%(\d+)\b')
DEF=re.compile(r'^  %(\d+) = (.*)$')
LABEL=re.compile(r'^; <label>:(\d+)')
MIN=re.compile(r'call i32 @dx\.op\.binary\.i32\(i32 40, i32 %(\d+), i32 (-?\d+)\)')
LOAD=re.compile(r'call %dx\.types\.ResRet\.(?:i32|f32) @dx\.op\.rawBufferLoad\.(?:i32|f32)\(i32 139, %dx\.types\.Handle %\d+, i32 %(\d+), i32 undef, i8 \d+, i32 \d+\)')

def max_address(code, n):
    left=re.fullmatch(r'shl i32 %(\d+), (\d+)',code.get(n,''))
    if not left or int(left[2])>=32: return None
    base=code.get(int(left[1]),'')
    right=re.fullmatch(r'lshr i32 %\d+, (\d+)',base)
    mask=re.fullmatch(r'and i32 %\d+, (-?\d+)',base)
    reverse=re.fullmatch(r'and i32 (-?\d+), %\d+',base)
    bound=MIN.fullmatch(base)
    if right and int(right[1])<32: upper=UINT>>int(right[1])
    elif mask or reverse: upper=int((mask or reverse)[1]) & UINT
    elif bound: upper=int(bound[2]) & UINT
    else: return None
    # Unbounded integer shift; a wrapped 32-bit maximum is not an upper bound.
    return upper << int(left[2])

def canonical(text, prove):
    lines=[]
    code={}
    for line in text.splitlines():
        label=LABEL.match(line)
        if label:
            lines.append('label %'+label[1])
            continue
        line=line.partition(';')[0].rstrip()
        if not line: continue
        if d:=DEF.fullmatch(line):
            assert int(d[1]) not in code
            code[int(d[1])]=d[2]
        lines.append(line)
    aliases={}
    maxima=[]
    if prove:
        addresses={int(load[1]) for body in code.values() if (load:=LOAD.fullmatch(body))}
        for k in addresses:
            guard=MIN.fullmatch(code.get(k,''))
            if not guard or int(guard[2])!=CAP: continue
            address=int(guard[1])
            limit=max_address(code,address)
            if limit is not None and limit<=CAP:
                aliases[k]=address
                maxima.append(limit)
    removed=sorted(aliases)
    def remap(m):
        k=int(m[1])
        original=aliases.get(k,k)
        return '%'+str(original-bisect_left(removed,original))
    result=[]
    for line in lines:
        d=DEF.fullmatch(line)
        if d and int(d[1]) in aliases: continue
        result.append(SSA.sub(remap,line))
    return result,len(removed),max(maxima,default=0)

def metadata(data):
    assert data[:4]==b'DXBC' and struct.unpack_from('<I',data,24)[0]==len(data)
    count,=struct.unpack_from('<I',data,28)
    parts=[]
    for pos in struct.unpack_from('<'+str(count)+'I',data,32):
        code,length=struct.unpack_from('<4sI',data,pos)
        assert pos+8+length<=len(data)
        parts.append((code,None if code==b'DXIL' else data[pos+8:pos+8+length]))
    assert sum(k==b'DXIL' for k,_ in parts)==1 and any(k==b'PSV0' for k,_ in parts)
    return parts

def audit(r):
    assert r['variant']=='address'
    shader=r['shader']
    assert shader.endswith('.Cs')
    h=shader[:-3]
    assert not list(install.glob(f'bin/shader-replace/**/{h}.*'))
    parts=[]
    ir=[]
    dxc=root/'rx7900xtx/local/opt13/amd/rga-2.15/utils/dx12/dxc/dxc.exe'
    for variant,field in [('shipping','before_sha256'),('address','after_sha256')]:
        f=output/variant/(shader+'.dxil')
        assert sha256(f.read_bytes()).hexdigest()==r[field]
        parts.append(metadata(f.read_bytes()))
        asm=f.with_suffix('.ll')
        subprocess.run([str(dxc),'-dumpbin','-Fc',str(asm),str(f)],check=True)
        ir.append(canonical(asm.read_text(encoding='utf8'),variant=='shipping'))
    if parts[0]!=parts[1]:return 0,0,'metadata'
    if ir[0][0]!=ir[1][0]:
        diff=difflib.unified_diff(ir[0][0],ir[1][0],n=1,lineterm='')
        (work/(h+'.diff')).write_text('\n'.join(diff),encoding='utf8')
        return 0,0,'other_ir_change'
    count,limit=ir[0][1:]
    if count<=0:return 0,0,'no_guard'
    for field in ['target','wave','lds_bytes']:
        if r['old_'+field]!=r['new_'+field]:return count,limit,'layout'
    if r['old_target']!='gfx1100' or r['old_wave'] not in ('32','64'):return count,limit,'profile'
    for field in ['vgpr','sgpr','scratch_bytes','static_scratch_ops','static_readfirstlane_ops']:
        if int(r['new_'+field])>int(r['old_'+field]):return count,limit,'regression_'+field
    if int(r['new_isa_bytes'])*100>99*int(r['old_isa_bytes']):return count,limit,'small_delta'
    return count,limit,'approved'

def main():
    assert max_address({1:'lshr i32 %0, 5',2:'shl i32 %1, 2'},2)==536870908
    assert max_address({1:'lshr i32 %0, 1',2:'shl i32 %1, 2'},2)>CAP
    assert max_address({1:'and i32 %0, -32',2:'shl i32 %1, 2'},2)>CAP
    rows=[]
    for r in read(here/'pairs.csv'):
        if r['variant']!='address' or not r['shader'].endswith('.Cs'): continue
        count,maximum,state=audit(r)
        filename=r['shader'][:-3]+'.compute.dxil'
        print(filename[:4],count,maximum,state)
        rows.append(dict(file=filename,status=state,removed=count,max_operand=maximum,
                    isa_before=r['old_isa_bytes'],isa_after=r['new_isa_bytes'],
                    vgpr_before=r['old_vgpr'],vgpr_after=r['new_vgpr'],sha256=r['after_sha256']))
    assert rows
    with (here/'selection.csv').open('w',encoding='ascii',newline='') as f:
        w=csv.DictWriter(f,fieldnames=list(rows[0]));w.writeheader();w.writerows(rows)
    if not any(r['status']=='approved' for r in rows):return
    approved=work/'approved'
    approved.mkdir(exist_ok=False)
    for r in rows:
        if r['status']!='approved':continue
        data=(output/'address'/r['file'].replace('.compute.', '.Cs.')).read_bytes()
        assert sha256(data).hexdigest()==r['sha256']
        (approved/r['file']).write_bytes(data)
if __name__=='__main__':
    if not __debug__: raise RuntimeError('Do not disable assertions')
    main()
