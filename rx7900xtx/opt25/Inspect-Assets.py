"""Read only file metadata and validated DirectStorage record headers. No game payloads."""
import argparse
from collections import Counter
import csv
from pathlib import Path
import re
import struct
import zlib

def inspect(home, output, previous):
    game = Path((home/'game-dir.txt').read_text(encoding='utf-8-sig').strip())
    names = {}
    groups = Counter()
    counts = Counter()
    for file in game.rglob('*'):
        if not file.is_file():
            continue
        rel = file.relative_to(game).as_posix().lower()
        parts = rel.split('/')
        group = (parts[-2] if len(parts) > 1 and file.suffix.lower() == '.ttpf'
                 else 'other_pack' if parts[0] == 'pack'
                 else file.stem if file.suffix == '.rpf' else 'other')
        size = file.stat().st_size
        names[rel] = (group, size)
        groups[group] += size
        counts[group] += 1
    log = (home/'checks/reference-Opt19.log').read_text(encoding='utf-8-sig',errors='replace')
    log = re.sub(r'\x1b\[[0-9;]*m','',log)
    begin = int(re.search(r'dstorage store: read .*? entries=(\d+)',log)[1])
    cache = home/'cache/dstorage'
    index = (cache/'index.bin').read_bytes()
    if index[:16] != b'larp dstorage\0\0\0' or (len(index)-48)%72:
        raise ValueError("Unrecognized index")
    reference = (previous/'cache/dstorage/index.bin').read_bytes()
    prefix_ok = index.startswith(reference) and len(reference) == 48+72*begin
    stats = {k: [0]*6 for k in groups}
    spans = []
    with (cache/'data.bin').open('rb') as data:
        for i, start in enumerate(range(48,len(index),72)):
            rec = index[start:start+72]
            if zlib.crc32(rec[:68]) != int.from_bytes(rec[68:], 'little'):
                raise ValueError(f'bad index CRC at {i}')
            _,size,_,offset,src,_,dst,_,pos,n,stored,_,_ = struct.unpack('<QQQQIIIIQIIII',rec)
            if n > 4096 or stored != dst or src+offset > size:
                raise ValueError(f'out of range at {i}')
            data.seek(pos)
            if data.read(56) != b'LDSR'+struct.pack('<I',n)+rec[:48]:
                raise ValueError(f'unmatched record at {i}')
            rel = '/'.join(Path(data.read(n).decode()).parts[1:]).lower()
            group, actual_size = names[rel]
            if actual_size != size:
                raise ValueError(f'file size mismatch at {i}')
            spans.append((group,rel,offset,offset+src))
            row=stats[group]
            row[0]+=1
            row[1]+=src
            row[2]+=dst
            if prefix_ok and i>=begin:
                row[3]+=1
                row[4]+=src
                row[5]+=dst
    output.mkdir(parents=True,exist_ok=True)
    with (output/'asset-inventory.csv').open('w',newline='',encoding='utf-8-sig') as f:
        out=csv.writer(f)
        out.writerow(['group','files','gameBytes','cacheRecords','sourceBytes','decodedBytes',
                      'appendedRecords','appendedSourceBytes','appendedDecodedBytes'])
        for k, size in groups.most_common():
            out.writerow([k,counts[k],size,*stats[k][:3],*(stats[k][3:] if prefix_ok else ['']*3)])
    # Counterfactual I/O grouping. Metadata order is not execution order.
    # This is a physical-layout bound, never a prediction for the runtime.
    with (output/'asset-locality.csv').open('w',newline='',encoding='utf-8-sig') as f:
        out=csv.writer(f)
        out.writerow(['scope','group','records','sourceBytes','gapLimitBytes','spanLimitBytes',
                      'physicalGroupsIgnoringTime','joinsIgnoringTime','gapBytes'])
        for scope, batch in [('history',spans),('appended',spans[begin:] if prefix_ok else [])]:
            for category in ['terrain','maps','other']:
                items=sorted((rel,lo,hi) for k,rel,lo,hi in batch if
                    (k if k in ('terrain','maps') else 'other')==category)
                if not items:
                    continue
                for gap_limit in (0,4096):
                    last=None
                    start=end=joins=extra=0
                    for file,lo,hi in items:
                        if last==file and 0<=lo-end<=gap_limit and hi-start<=1048576:
                            extra+=lo-end
                            joins+=1
                        else:
                            start=lo
                        end=hi
                        last=file
                    out.writerow([scope,category,len(items),sum(hi-lo for _,lo,hi in items),
                                  gap_limit,1048576,len(items)-joins,joins,extra])
    totals=[sum(v[i] for v in stats.values()) for i in range(6)]
    print('files',len(names),'GiB',round(sum(groups.values())/2**30,3),
          'start',begin,'Opt16_prefix_matches',prefix_ok,'records_and_bytes',totals)
    for k in ['terrain','maps','props','interiors','peds']:
        print(k,'GiB',round(groups[k]/2**30,3),'records_and_bytes',stats[k])
    for i in [2,5]:
        if totals[i]:
            print('terrain+maps decoded share',round(100*(stats['terrain'][i]+stats['maps'][i])/totals[i],2))

if __name__ == '__main__':
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument('home',type=Path)
    ap.add_argument('previous',type=Path)
    ap.add_argument('output',type=Path)
    args=ap.parse_args()
    inspect(args.home,args.output,args.previous)
