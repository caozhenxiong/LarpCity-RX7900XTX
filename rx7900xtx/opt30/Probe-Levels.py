"""Sample zlib blocks from levels.rpf. No decoded bytes are persisted."""
import sys,zlib,re,csv
from pathlib import Path
home=Path(sys.argv[1])
scratch=Path(sys.argv[2])
file=Path((home/'game-dir.txt').read_text(encoding='utf-8-sig').strip())/'levels.rpf'
rows=[]
with file.open('rb') as f, (scratch/'blocks.txt').open('w') as idx:
    for start in [0,256<<20,1<<30,8<<30,32<<30,64<<30]:
        f.seek(start)
        buf=f.read(12<<20)
        blocks=[]
        end=0
        for m in re.finditer(b'\x78[\x01\x5e\x9c\xda]',buf):
            i=m.start()
            if i<end:continue
            try:
                d=zlib.decompressobj()
                data=buf[i:i+(512<<10)]
                decoded=d.decompress(data,(256<<10)+1)
            except zlib.error:continue
            if not d.eof or len(decoded)<4096:continue
            size=len(data)-len(d.unused_data)
            end=i+size
            blocks.append((i,size,len(decoded)))
            print(start+i,size,len(decoded),zlib.adler32(decoded),file=idx)
        near=sum(1 for (i,n,_),(j,m,_) in zip(blocks,blocks[1:]) if j-i-n<=4096 and j+m-i<=524288)
        rows.append([start,len(buf),len(blocks),sum(n for _,n,_ in blocks),sum(k for _,_,k in blocks),near])
with (home/'checks/validation/levels-probe.csv').open('w',newline='') as out:
    w=csv.writer(out)
    w.writerow(['start','bytesScanned','verifiedStreams','compressedBytes','decodedBytes','nearAdjacentPairsIgnoringTime'])
    w.writerows(rows)
print('Checksummed, non-overlapping streams only. Physical locality is not an I/O trace.',rows)
