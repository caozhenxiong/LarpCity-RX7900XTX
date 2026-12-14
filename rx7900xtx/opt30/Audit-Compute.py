"""Audit five Opt25 compute shaders without running the game or writing shader bytes.

Run with 64-bit Python 3 on Windows: python -B rx7900xtx/opt30/Audit-Compute.py
Only compute.csv in the Opt30 validation folder is written. Times describe
ranked GPU stretches, not frame savings or measured native queue overlap.
"""
import argparse
import csv
import ctypes as ct
import hashlib
import io
import json
import os
from pathlib import Path
import re
import struct
import uuid

# Shader ID -> Opt25 VSH1 path below cache/shaders. Join to the independent
# opt03_warm export on the actual DXIL digest, not on a file name or size.
CANDIDATES = {
    "e30970f1727063fd": "26/f03884db6ec7a7e7768a60040b46ae76c9b2a5503c0d0b740cab9ca5b81807",
    "4a05640ec16718ad": "35/182938184e9d103fe6f8fa9acb1886d3118d14fcbe9c777f784f5625cf519f",
    "82a2ad6d07417d36": "15/28eb7cab63556673dd478700e870961c9c9b8c1855428201fff543712954ab",
    "cb90a66c7fe122aa": "11/791860a5eecabd18ae9a4267218d2b944f3be9ae18862e21da4e09a10b5f3d",
    "3cf39f4495b908d0": "11/d781a743aa39c86c573906f5c77f7647e9d214ef176f86590c286c32913db1",
}

def check(ok, message):
    if not ok:
        raise ValueError(message)


# Unkeyed BLAKE3, 32-byte output only, for the small shader blobs in this
# audit. The Windows host does not require installing Python packages.
IV = struct.unpack(">8I", bytes.fromhex(
    "6A09E667BB67AE853C6EF372A54FF53A510E527F9B05688C1F83D9AB5BE0CD19"))
MASK = 0xffffffff


def compress(cv, words, index, length, flags):
    state = list(cv) + list(IV[:4]) + [index, 0, length, flags]

    def mix(a, b, c, d, x, y):
        for value, r1, r2 in ((x, 16, 12), (y, 8, 7)):
            state[a] = (state[a] + state[b] + value) & MASK
            v = state[d] ^ state[a]
            state[d] = ((v >> r1) | (v << (32 - r1))) & MASK
            state[c] = (state[c] + state[d]) & MASK
            v = state[b] ^ state[c]
            state[b] = ((v >> r2) | (v << (32 - r2))) & MASK

    for _ in range(7):
        for i in range(4):
            mix(i, i + 4, i + 8, i + 12, words[i * 2], words[i * 2 + 1])
        for i in range(4):
            mix(i, (i + 1) % 4 + 4, (i + 2) % 4 + 8, (i + 3) % 4 + 12,
                words[i * 2 + 8], words[i * 2 + 9])
        words = [words[i] for i in (2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8)]
    return tuple(state[i] ^ state[i + 8] for i in range(8))


def blake3(data):
    def tree(span, index, root=0):
        if len(span) > 1024:
            split = 1 << ((len(span) - 1).bit_length() - 1)
            left = tree(span[:split], index)
            right = tree(span[split:], index + split // 1024)
            return compress(IV, left + right, 0, 64, 4 | root)
        cv = IV
        for off in range(0, max(len(span), 1), 64):
            chunk = span[off:off + 64]
            flags = int(off == 0) | ((2 | root) if len(span) - off <= 64 else 0)
            cv = compress(cv, struct.unpack("<16I", chunk.ljust(64, b"\0")), index,
                          len(chunk), flags)
        return cv

    return struct.pack("<8I", *tree(data, 0, 8)).hex()


def read_shader(raw):
    # Mirrors crates/larp-gpu/src/shader_cache.rs::decode, including the
    # byte-wide root slot lists and the variable-sized metadata suffix.
    stream = io.BytesIO(raw)

    def word():
        return struct.unpack("<I", stream.read(4))[0]

    def records(width):
        return [struct.unpack("<" + "I" * width, stream.read(4 * width)) for _ in range(word())]

    check(stream.read(4) == b"VSH1" and word() == 7, "Expected a VSH1 Cs entry")
    dxil = stream.read(word())
    check(dxil.startswith(b"DXBC"), "DXIL container missing")
    user = records(4)
    samplers, static = records(4), records(10)
    cbvs, srvs, uavs = [list(stream.read(word())) for _ in range(3)]
    indexed, half = records(5), records(2)
    accesses, meetings = word(), (word(), word())
    reads, views = records(4), records(2)
    check(not stream.read(1), "Unexpected trailing metadata")
    check(not any((samplers, static, cbvs, uavs, indexed, half, accesses, *meetings))
          and srvs == [252, 253, 255], "Unexpected bindings or extra views")
    bases = [u[0] for u in user if u[2] == 6 + 0x104]  # Other(USER_GROUP_BASE)
    check(len(bases) == 1 and all(u[2] in (0, 2, 266) for u in user), "Unexpected user roots")
    dwords = ((max(u[0] for u in user) + 4) // 4) * 4
    check(dwords == 12 and bases[0] in (10, 11), "Unexpected split dispatch ABI")
    return dxil, dict(stage="Cs", constants=dwords, groupBaseIndex=bases[0],
                      rootSrvs="252|253|255", rootCbvs=len(cbvs), rootUavs=len(uavs),
                      samplers=len(samplers), staticSamplers=len(static), indexedViews=len(indexed),
                      userData=json.dumps(user), constantReads=json.dumps(reads),
                      slotViews=json.dumps(views), metadataSha256=hashlib.sha256(raw[12+len(dxil):]).hexdigest())


# IDxcCompiler3::Disassemble via dxcompiler.dll. Keep the DXIL in memory.
Pointer = ct.c_void_p


class DxcBuffer(ct.Structure):
    _fields_ = [("data", Pointer), ("size", ct.c_size_t), ("encoding", ct.c_uint)]


def method(obj, index, result, *args):
    vtable = ct.cast(obj, ct.POINTER(ct.POINTER(Pointer)))[0]
    return ct.WINFUNCTYPE(result, Pointer, *args)(vtable[index])


def disassemble(lib, data):
    compiler, result, text = Pointer(), Pointer(), Pointer()
    buf = DxcBuffer(ct.cast(ct.c_char_p(data), Pointer), len(data), 0)
    try:
        create = lib.DxcCreateInstance
        create.argtypes = [Pointer, Pointer, Pointer]
        create.restype = ct.c_long
        check(create(uuid.UUID("73e22d93-e6ce-47f3-b5bf-f0664f39c1b0").bytes_le,
                     uuid.UUID("228b4687-5a6a-4730-900c-9702b2203f54").bytes_le,
                     ct.byref(compiler)) == 0 and compiler, "Cannot create IDxcCompiler3")
        call = method(compiler, 4, ct.c_long, Pointer, Pointer, Pointer)
        iid = uuid.UUID("58346cda-dde7-4497-9461-6f87af5e0659").bytes_le
        check(call(compiler, ct.byref(buf), iid, ct.byref(result)) == 0 and result,
              "DXC disassembly failed")
        get = method(result, 4, ct.c_long, Pointer)
        check(get(result, ct.byref(text)) == 0 and text, "DXC result missing")
        addr = method(text, 3, Pointer)(text)
        size = method(text, 4, ct.c_size_t)(text)
        return ct.string_at(addr, size).decode("utf-8", errors="replace")
    finally:
        for ptr in (text, result, compiler):
            if ptr:
                method(ptr, 2, ct.c_uint)(ptr)


def analyze(text):
    group = re.search(r"NumThreads=\((\d+,\d+,\d+)\)", text)
    check("Compute Shader" in text and group, "Compute entry point missing")
    calls = set(re.findall(r"call [^@\n]+@dx\.op\.(\w+)", text))
    allowed = set(("annotateHandle binary bufferLoad bufferStore cbufferLoadLegacy "
                   "createHandleFromBinding createHandleFromHeap getDimensions groupId "
                   "legacyF16ToF32 rawBufferLoad rawBufferStore tertiary threadIdInGroup "
                   "unary unaryBits waveReadLaneFirst").split())
    check(calls <= allowed and {"createHandleFromHeap", "rawBufferStore"} <= calls,
          f"Unexpected DXIL operations: {calls - allowed}")
    annotations = [line for line in text.splitlines()
                   if "call " in line and "@dx.op.annotateHandle(" in line]
    check(annotations and all("resource: " in line for line in annotations),
          "Resource annotations missing")
    resources = {line.split("resource: ")[-1].strip() for line in annotations}
    buffers = {"CBuffer", "ByteAddressBuffer", "RWByteAddressBuffer",
               "TypedBuffer<4xF32>", "RWTypedBuffer<4xF32>"}
    check(resources <= buffers, f"Unexpected resource classes: {resources - buffers}")
    return dict(threads=group[1].replace(",", "x"), resources="|".join(sorted(resources)),
                handleAnnotations=len(annotations), dxOps="|".join(sorted(calls)))


def table(path):
    with path.open(encoding="utf-8-sig", newline="") as fp:
        return list(csv.DictReader(fp))


def measure(rows, key):
    frames = {}
    ranked = {}
    for row in rows:
        if row["queue"] != "compute":
            continue
        window, count = int(row["window"]), int(row["frames"])
        check(count > 0 and count == frames.setdefault(window, count), "Bad frame count")
        if row["shader"] != key or row["kind"] != "compute" or row["stage"] != "compute":
            continue
        check(window not in ranked, "Duplicate window")
        ranked[window] = row
    check(ranked, f"No GPU timings for {key}")
    all_frames = sum(frames.values())
    shown = sum(frames[i] for i in ranked)
    total = sum(float(row["msPerFrame"]) * frames[i] for i, row in ranked.items())
    # Unranked times are unknown. Zero-fill only to report the visible
    # contribution divided by all observed frames, not a predicted speedup.
    return dict(queue="compute", allWindows=len(frames), allFrames=all_frames,
                rankedWindows=len(ranked), rankedFrames=shown,
                stretches=sum(int(row["stretches"]) for row in ranked.values()),
                rankedMsPerFrame=f"{total/shown:.8f}",
                visibleMsPerAllFrames=f"{total/all_frames:.8f}",
                windowMsPerFrame="|".join(f"{i}:{r['msPerFrame']}" for i, r in ranked.items()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace", type=Path, default=Path(__file__).resolve().parents[3])
    parser.add_argument("--dxc", type=Path, help="x64 Microsoft Windows SDK dxcompiler.dll")
    args = parser.parse_args()
    root = args.workspace.resolve()
    old, new = (root / f"LarpCity-RX7900XTX-Opt{v}" for v in (25, 30))
    source = root / "LarpCity-RX7900XTX/rx7900xtx/local/opt19/final.csv"
    policy = root / "LarpCity-RX7900XTX/crates/larp-gpu/src/draw/opt26.rs"
    allowed = dict(re.findall(r'"([a-f0-9]{16})"\s*=>\s*"([a-f0-9]{64})"',
                              policy.read_text(encoding="utf-8")))
    check(allowed.keys() == CANDIDATES.keys(), "Unexpected runtime policy entries")
    gpu = new / "checks/reference-Opt25.gpu.csv"
    output = new / "checks/validation/compute.csv"
    sdk = Path(os.environ["ProgramFiles(x86)"]) / "Windows Kits/10/bin"
    dll = args.dxc or max(sdk.glob("10.*/x64/dxcompiler.dll"))
    lib = ct.WinDLL(str(dll.resolve()))
    check(blake3(b"") == "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
          and blake3(b"abc") == "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85",
          "BLAKE3 self-test failed")
    manifest, rows = table(source), table(gpu)
    gpu_digest = hashlib.sha256(gpu.read_bytes()).hexdigest()
    replacements = set()
    for build in (old, new):
        folder = build / "bin/shader-replace"
        check(folder.is_dir(), f"Missing {folder}")
        replacements.update(p.name.split(".")[0].lower() for p in folder.rglob("*.dxil"))
    reports = []
    for key, leaf in CANDIDATES.items():
        check(key not in replacements, f"Shader {key} is overridden")
        cache = old / "cache/shaders" / leaf
        raw = cache.read_bytes()
        dxil, metadata = read_shader(raw)
        digest = blake3(dxil)
        check(digest == allowed[key], f"Runtime policy mismatch for {key}")
        matches = [r for r in manifest if r["id"] == key + "-0" and r["stage"] == "Cs"
                   and int(r["bytes"]) == len(dxil) and r["dxil"] == digest]
        check(len(matches) == 1, f"DXIL mismatch for {key}")
        report = dict(shader=key, dxilBlake3=digest, dxilBytes=len(dxil),
                      cacheSha256=hashlib.sha256(raw).hexdigest(),
                      cachePath=cache.relative_to(root).as_posix(),
                      manifestPath=source.relative_to(root).as_posix(),
                      policyPath=policy.relative_to(root).as_posix(),
                      gpuPath=gpu.relative_to(root).as_posix(), gpuSha256=gpu_digest,
                      dxCompilerVersionDir=dll.parents[1].name, replacement=False)
        report.update(metadata)
        report.update(analyze(disassemble(lib, dxil)))
        report.update(measure(rows, key))
        reports.append(report)
        print(key, report["threads"], report["resources"], report["visibleMsPerAllFrames"])
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("w", encoding="utf-8-sig", newline="") as fp:
        writer = csv.DictWriter(fp, fieldnames=reports[0].keys())
        writer.writeheader()
        writer.writerows(reports)
    total = sum(float(r["visibleMsPerAllFrames"]) for r in reports)
    print(f"{len(reports)} validated, visible ranked time {total:.6f} ms/frame across "
          f"{reports[0]['allFrames']} frames. This is not a frame saving.")
    print(output)


if __name__ == "__main__":
    main()
