"""Audit the RX 7900 XTX batch after offline replay. No cache or install writes."""
import collections
import hashlib
import os
from pathlib import Path
import re
import struct
import subprocess

ROOT = Path(__file__).resolve().parents[2]
D = ROOT / "rx7900xtx/local/opt03"
OLD = ROOT.parent / "LarpCity-RX7900XTX-Opt02"
NEW = ROOT.parent / "LarpCity-RX7900XTX-Opt03"
DXC = Path(os.environ["ProgramFiles(x86)"]) / "Windows Kits/10/bin/10.0.26100.0/x64/dxc.exe"
TRANSLATED = "39f0e9aeb156a61c 2dc364df5d3278b8 915ed81ea580a276 34fb51b8a0312e82 fd46520032208bed 8bbcbda6008eaa37 71883e40620a567a 8cb27ccf2d50c606 f8425d3c03df62a0 940c2635dc1312f4".split()
RT = ["6d7fe7745ab9c6d8", "f22a76fcb967ee59"]


def check(condition, message):
    if not condition:
        raise ValueError(message)


def parts(data):
    def u32(off):
        return struct.unpack_from("<I", data, off)[0]
    check(data[:4] == b"DXBC" and u32(24) == len(data), "bad DXBC")
    result = {}
    for i in range(u32(28)):
        off = u32(32 + 4 * i)
        tag = data[off:off + 4]
        check(tag not in result and off + 8 + u32(off + 4) <= len(data), "invalid DXBC part")
        result[tag] = data[off + 8:off + 8 + u32(off + 4)]
    check(b"PSV0" in result and b"DXIL" in result, "missing binding table or code")
    return result


def stats(p):
    s = subprocess.check_output([DXC, "-dumpbin", p], text=True)
    effects = collections.Counter(re.findall(r"call [^@\n]*@dx\.op\.(\w+)", s))
    for name in ["atomicrmw", "store i32", "load i32", "br i1", "getelementptr", "cmpxchg"]:
        effects[name] = s.count(" " + name + " ")
    groups = re.findall(r"^; (?:WaveSize|NumThreads)=.+", s, re.M)
    return effects, groups, len(re.findall(r"^  %\d+ =", s, re.M)), s.count("select i1 ")


def cached_metadata(install, wanted):
    # Exact payload lookup, including the metadata that the host needs to bind
    # 16-bit typed buffers. Different generations can have identical DXIL.
    sizes = {len(x) for x in wanted}
    hits = collections.defaultdict(set)
    for folder in (install / "cache/shaders").iterdir():
        if not folder.is_dir():
            continue
        for e in os.scandir(folder):
            if not e.is_file() or not any(n + 12 <= e.stat().st_size <= n + 4096 for n in sizes):
                continue
            with open(e.path, "rb") as f:
                header = f.read(12)
                if header[:4] != b"VSH1":
                    continue
                n = struct.unpack_from("<I", header, 8)[0]
                if n not in sizes:
                    continue
                payload = f.read(n)
                if payload in wanted:
                    hits[wanted[payload]].add(header[:8] + f.read())
            if len(hits) == len(wanted):
                return hits
    return hits


def main():
    before, after = {}, {}
    for heap, sub in [(1000000, ""), (2097152, "heap-2097152")]:
        totals = [0] * 6
        print("Heap", heap, "DXIL bytes, SSA definitions, selects (baseline -> candidate), candidate SHA256")
        for key in TRANSLATED + RT:
            name = key + ".compute.dxil"
            expected = collections.Counter()
            if key in TRANSLATED:
                a = D / "base" / sub / name
                b = D / "final" / sub / name
                previous = D / ("math" if key.startswith("fd465") else "all") / sub / name
                check(previous.read_bytes() == b.read_bytes(), key + " differs from experiment")
                check(not (NEW / "bin/shader-replace" / sub / name).exists(), key + " shadowed")
                if not sub:
                    before[a.read_bytes()] = key
                    after[b.read_bytes()] = key
            else:
                a = OLD / "bin/shader-replace" / sub / name
                ab = D / "rt/combined" / f"{key}.{heap}.base.dxil"
                b = D / "rt/combined" / f"{key}.{heap}.opt.dxil"
                check(a.read_bytes() == ab.read_bytes(), key + " RT baseline mismatch")
                installed = NEW / "bin/shader-replace" / sub / name
                check(installed.read_bytes() == b.read_bytes(), key + " RT install mismatch")
                if key == RT[0]:
                    expected.update({"unaryBits": 2, "br i1": 2, "flattenedThreadIdInGroup": 1,
                                     "waveReadLaneFirst": 1})
                else:
                    expected.update({"unaryBits": 5, "br i1": 5})
            ba, bb = a.read_bytes(), b.read_bytes()
            pa, pb = parts(ba), parts(bb)
            check(pa.keys() == pb.keys(), key + " changed part set")
            check(all(pa[t] == pb[t] for t in pa if t not in (b"DXIL", b"HASH")), key + " changed interface")
            ca, ga, na, sa = stats(a)
            cb, gb, nb, sb = stats(b)
            check(ga == gb and ca == cb + expected, key + " unexpected group or operation change")
            check(nb < na and sb <= sa, key + " no static reduction")
            values = [len(ba), len(bb), na, nb, sa, sb]
            print(key, *values, hashlib.sha256(bb).hexdigest(), flush=True)
            totals = [a + b for a, b in zip(totals, values)]
        print("total", *totals, flush=True)
    ma = cached_metadata(OLD, before)
    mb = cached_metadata(NEW, after)
    for key in TRANSLATED:
        check(ma[key] & mb[key], key + " missing or binding metadata differs")
    print("PASS 20 translated and 4 RT variants, both heaps. 10 production cache outputs with matching VSH1 metadata.")


if __name__ == "__main__":
    main()
