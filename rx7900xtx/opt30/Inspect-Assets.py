"""Compare Opt25 and Opt19 using logs, metadata and validated DirectStorage headers. No game payloads."""
import argparse
from datetime import datetime
from hashlib import sha256
from math import ceil
from collections import Counter
import csv
from pathlib import Path
import re
import struct
import zlib


def verify_references(home, previous, current, output):
    rows = []
    for build, origin in [('Opt19',previous), ('Opt25',current)]:
        suffixes = ['.log','.csv','.windows.csv']
        if build == 'Opt25':
            suffixes += ['.architecture.csv','.assets.csv','.asset-hitches.csv']
        for suffix in suffixes:
            ref = home/f'checks/reference-{build}{suffix}'
            real = origin/f'logs/play-{build}{suffix}'
            digest = sha256(real.read_bytes()).hexdigest()
            if sha256(ref.read_bytes()).hexdigest() != digest:
                raise ValueError(f'{ref.name} differs from {real.name}')
            rows.append((ref.name,real.name,digest))
    with (output/'asset-sources.csv').open('w',newline='',encoding='utf-8-sig') as f:
        writer=csv.writer(f)
        writer.writerow(['reference','original','sha256'])
        writer.writerows(rows)


def stamps(t):
    return datetime.fromisoformat(t.replace('Z','+00:00'))


def read_rows(path):
    with path.open(encoding='utf-8-sig',newline='') as f:
        return list(csv.DictReader(f))


def read_windows(checks,build):
    # Same gameplay exclusions as Compare-Opt25: skip the first loading interval
    # (>=500 ms peak), low draw-count intervals, timed GPU capture and its cooldown.
    log=(checks/f'reference-{build}.log').read_text(encoding='utf-8-sig',errors='replace')
    windows=read_rows(checks/f'reference-{build}.windows.csv')
    log=re.sub(r'\x1b\[[0-9;]*m','',log)
    present=None
    heads={}
    begin=end=None
    for line in log.splitlines():
        if build+' GPU sample begin ' in line:
            begin=stamps(line.split()[0])
        elif build+' GPU sample end ' in line:
            end=stamps(line.split()[0])
        elif build+' present_us [' in line:
            present=[int(n) for n in line.split('present_us [',1)[1].rstrip(' ]').split(',')]
        elif ' fps, ' in line and ' draws/frame;' in line:
            stamp=stamps(line.split()[0])
            if present is None or stamp in heads:
                raise ValueError('missing or ambiguous present sequence')
            heads[stamp]=present
            present=None
    if begin is None or end is None or begin>=end:
        raise ValueError('Expected a single GPU capture')
    cooldown=min(t for t in heads if t>end)
    selected=[]
    for i,w in enumerate(windows):
        t=stamps(w['endUTC'])
        # Headline timestamps are truncated to milliseconds in the CSV.
        t,us=next((h,us) for h,us in heads.items() if 0 <= (h-t).total_seconds()<0.001)
        if len(us)!=int(w['frames']):
            raise ValueError(f'present count mismatch, {build}, {t}')
        if (i==0 and float(w['maxMs'])>=500) or int(w['draws'])<5000 or begin<t<=cooldown:
            continue
        selected.append((t,w,us))
    return selected


def summarize(home,output):
    checks=home/'checks'
    with (output/'asset-baseline.csv').open('w',newline='',encoding='utf-8-sig') as f:
        writer=csv.writer(f)
        writer.writerow(['build','reports','frames','seconds','fps','low1PctFps','p99Ms','frames50ms',
                         'frames100ms','minCommitMarginMiB','minAvailableMiB'])
        for build in ['Opt19','Opt25']:
            selected=read_windows(checks,build)
            samples=sorted(us for _,_,values in selected for us in values)
            tail=ceil(len(samples)/100)
            seconds=sum(float(w['estSeconds']) for _,w,_ in selected)
            row=[build,len(selected),len(samples),round(seconds,3),round(len(samples)/seconds,2),
                 round(1e6*tail/sum(samples[-tail:]),2),samples[ceil(.99*len(samples))-1]/1000,
                 sum(x>=50000 for x in samples),sum(x>=100000 for x in samples),
                 min(float(w['systemMarginMinMiB']) for _,w,_ in selected),
                 min(float(w['systemFreeMinMiB']) for _,w,_ in selected)]
            writer.writerow(row)
            print('gameplay',row)
    summarize_assets(checks,output,selected)



def summarize_assets(checks,output,selected):
    asset=read_rows(checks/'reference-Opt25.assets.csv')
    hitch=read_rows(checks/'reference-Opt25.asset-hitches.csv')
    arch=read_rows(checks/'reference-Opt25.architecture.csv')
    eligible={}
    for t,w,values in selected:
        [report]=[a['report'] for a in arch if abs((stamps(a['utc'])-t).total_seconds())<0.1
                  and a['frames']==w['frames'] and a['draws']==w['draws']]
        eligible[report]=values
    selected_hitches=[]
    for h in hitch:
        report=next((a['report'] for a in arch if stamps(a['utc'])>=stamps(h['utc'])),None)
        if report in eligible:
            if eligible[report][int(h['idx'])-1]!=int(h['frame_us']):
                raise ValueError(f'frame mismatch, report={report} idx={h["idx"]}')
            selected_hitches.append(h)
    if len(selected_hitches)!=sum(x>=50000 for values in eligible.values() for x in values):
        raise ValueError('incomplete hitch coverage')
    print('Opt25 gameplay reports',','.join(eligible))
    fields=['queue_us','read_us','decode_us','store_us','execute_us','finish_us']
    with (output/'asset-observed.csv').open('w',newline='',encoding='utf-8-sig') as f:
        writer=csv.writer(f)
        writer.writerow(['scope','class','reports','requests','reportedBytes','cached',
                         *['max_'+x for x in fields],'frames50ms','peakReadFrames','peakDecodeFrames',
                         'peakStoreFrames','peakFinishFrames','decodePeakGe5msFrames','finishPeakGe5msFrames'])
        for scope,rows,hitches in [('recorded',asset,hitch),
                ('gameplay',[r for r in asset if r['report'] in eligible],selected_hitches)]:
            for group in sorted({r['class'] for r in rows}):
                data=[r for r in rows if r['class']==group]
                peaks=[h for h in hitches if h['resource']==group]
                tails=[h for h in hitches if h['tail']==group]
                row=[scope,group,len(data),*[sum(int(r[x]) for r in data) for x in ['requests','bytes','cached']],
                     *[max(int(r[x]) for r in data) for x in fields],len(hitches),
                     *[sum(h['part']==p for h in peaks) for p in ['read','decode','store']],len(tails),
                     sum(h['part']=='decode' and int(h['part_us'])>=5000 for h in peaks),
                     sum(int(h['finish_us'])>=5000 for h in tails)]
                writer.writerow(row)
                if group in ['levels','terrain','maps','props']:
                    print('observed',row)


def inspect(home, output, previous, current):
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
    output.mkdir(parents=True,exist_ok=True)
    verify_references(home, previous, current, output)
    log = (home/'checks/reference-Opt25.log').read_text(encoding='utf-8-sig',errors='replace')
    log = re.sub(r'\x1b\[[0-9;]*m','',log)
    begin = int(re.search(r'dstorage store: read .*? entries=(\d+)',log)[1])
    cache = current/'cache/dstorage'
    index = (cache/'index.bin').read_bytes()
    if index[:16] != b'larp dstorage\0\0\0' or (len(index)-48)%72:
        raise ValueError("Unrecognized index")
    reference = (previous/'cache/dstorage/index.bin').read_bytes()
    prefix_ok = index.startswith(reference) and len(reference) == 48+72*begin
    if not prefix_ok:
        raise ValueError('Opt19 index differs from the initial Opt25 prefix')
    stats = {k: [0]*6 for k in groups}
    spans = []
    with (cache/'data.bin').open('rb') as data:
        for i, start in enumerate(range(48,len(index),72)):
            rec = index[start:start+72]
            if zlib.crc32(rec[:68]) != int.from_bytes(rec[68:], 'little'):
                raise ValueError(f'bad index CRC at {i}')
            _,size,_,offset,src,_,dst,options,pos,n,stored,_,_ = struct.unpack('<QQQQIIIIQIIII',rec)
            if n > 4096 or stored != dst or src+offset > size:
                raise ValueError(f'out of range at {i}')
            if not (options & 0x1e):
                raise ValueError(f'non-BCPack cache entry at {i}')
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
    with (output/'asset-inventory.csv').open('w',newline='',encoding='utf-8-sig') as f:
        out=csv.writer(f)
        out.writerow(['group','files','gameBytes','cacheRecords','sourceBytes','decodedBytes',
                      'appendedRecords','appendedSourceBytes','appendedDecodedBytes'])
        for k, size in groups.most_common():
            out.writerow([k,counts[k],size,*stats[k][:3],*(stats[k][3:] if prefix_ok else ['']*3)])
    # This index contains only stored BCPack requests, which Opt30 does not join.
    # Count disjoint pairs by physical offsets and ignore all timing, command and lane constraints.
    # This is a physical-layout bound, never a prediction for the runtime.
    with (output/'asset-locality.csv').open('w',newline='',encoding='utf-8-sig') as f:
        out=csv.writer(f)
        out.writerow(['scope','group','records','sourceBytes','gapLimitBytes','spanLimitBytes',
                      'physicalGroupsIgnoringTime','joinsIgnoringTime','gapBytes','format','eligibleOpt30Pairs'])
        for scope, batch in [('history',spans),('appended',spans[begin:] if prefix_ok else [])]:
            for category in ['terrain','maps','props','levels','other']:
                items=sorted((rel,lo,hi) for k,rel,lo,hi in batch if
                    (k if k in ('terrain','maps','props','levels') else 'other')==category)
                if not items:
                    continue
                for gap_limit in (0,4096):
                    last=None
                    start=end=joins=extra=0
                    for file,lo,hi in items:
                        if last==file and 0<=lo-end<=gap_limit and hi-start<=524288:
                            extra+=lo-end
                            joins+=1
                            last=None
                            continue
                        else:
                            start=lo
                        end=hi
                        last=file
                    out.writerow([scope,category,len(items),sum(hi-lo for _,lo,hi in items),
                                  gap_limit,524288,len(items)-joins,joins,extra,'BCPack',0])
    totals=[sum(v[i] for v in stats.values()) for i in range(6)]
    print('files',len(names),'GiB',round(sum(groups.values())/2**30,3),
          'start',begin,'Opt19_prefix_matches',prefix_ok,'records_and_bytes',totals)
    for k in ['levels','terrain','maps','props','interiors','peds']:
        print(k,'GiB',round(groups[k]/2**30,3),'records_and_bytes',stats[k])
    for i in [2,5]:
        if totals[i]:
            print('terrain+maps decoded share',round(100*(stats['terrain'][i]+stats['maps'][i])/totals[i],2))

    summarize(home,output)

if __name__ == '__main__':
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument('home',type=Path)
    ap.add_argument('previous',type=Path)
    ap.add_argument('output',type=Path)
    ap.add_argument('--current',type=Path,help='Opt25 home, defaults to the sibling of Opt19')
    args=ap.parse_args()
    inspect(args.home,args.output,args.previous,args.current or args.previous.with_name(args.previous.name.replace("Opt19", "Opt25")))
