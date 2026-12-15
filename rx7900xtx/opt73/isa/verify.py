"""DXC interface and gfx1100 driver comparisons. No live cache writes."""
import argparse
import os
import subprocess
import re
import sys
import struct
from prepare import HERE, PRIVATE, ROOT, KEY
from proof import verify

sys.path.insert(0, str(ROOT / "rx7900xtx/opt69/isa"))
from audit import compile_root, disassemble, measure, digest, save
from capture import check, blake3

OPT70 = ROOT.parent / "LarpCity-RX7900XTX-Opt70"
RDTS = OPT70 / "tools/RDTS"
DXC = RDTS / "utils/dx12/dxc/dxc.exe"
RGA = RDTS / "rga.exe"
CANDIDATE = "7b2597ead04731e61e5038a86f79ec6f2f26e0265e9d30f7c63692580f5529d2"
BASE = "d62e550f32252606afd2ff5d44948065b5465cf2b83182c9c98c4a358902f4a4"


def metadata(reference):
    check(blake3(reference) == BASE, "Opt70 DXIL mismatch")
    prefix = struct.pack("<4sII", b"VSH1", 7, len(reference)) + reference
    for folder in (OPT70 / "cache/shaders").iterdir():
        with os.scandir(folder) as files:
            for entry in files:
                if entry.stat().st_size == len(prefix) + 982:
                    with open(entry.path, "rb") as stream:
                        data = stream.read()
                    if data.startswith(prefix):
                        return data[len(prefix):]
    raise ValueError("No exact VSH1 record for Opt70")


def fixture(work):
    env = dict(os.environ, TMP=str(work), TEMP=str(work))

    def execute(*args):
        subprocess.run(args, env=env, cwd=work, check=True)

    execute("cl.exe", "/nologo", "/std:c++17", "/W4", "/EHsc", "/O2", HERE / "gpu.cpp",
            "/link", "dxgi.lib", "d3d12.lib")
    for n, out in enumerate(("before.cso", "after.cso")):
        execute(DXC, "-T", "cs_6_6", "-E", "main", "-D", f"TRIAL={n}", "-Fo", out, HERE / "addresses.hlsl")
    execute(DXC, "-dumpbin", "-extractrootsignature", "-Fo", "fixture.bin", "before.cso")
    execute(work / "gpu.exe")


def run(work, gpu):
    meta = metadata((work / "mode-0.dxil").read_bytes())
    root = compile_root(DXC, work, meta, [])
    rows = []
    for number in (0, 4, 6, 14, 22):
        file = work / f"mode-{number}.dxil"
        mode = file.stem
        data = file.read_bytes()
        blob, interface = disassemble(DXC, work / mode, KEY, data, root)
        text = blob.with_suffix(".ll").read_text(encoding="utf-8-sig")
        if number == 0:
            expected = interface
            reference = text
        if number == 22:
            check(blake3(data) == CANDIDATE, "unexpected candidate digest")
        anchors = verify(reference, text)
        check(interface == expected, mode + " changed contract")
        threads, wave, model, _ = interface[0]
        check(threads == "32x1x1" and wave == "32", "unexpected workgroup or wave")
        metrics = measure(RGA, work / mode / "isa", blob, root, wave)
        rows.append(dict(mode=mode, shader=KEY, dxil_blake3=blake3(data), dxil_bytes=len(data),
                         root_sha256=digest(root), anchors=anchors, **metrics))
        print(mode, *(metrics[k] for k in ("isa_bytes", "vgpr", "peak_live_vgpr", "allocated_vgpr",
                                         "scratch_bytes", "lds_bytes", "machine_sha256")), flush=True)
    save(work / "audit.csv", rows)
    for k in ("scratch_bytes", "lds_bytes", "vgpr_spills", "sgpr_spills", "peak_live_vgpr",
              "allocated_vgpr", "isa_bytes"):
        check(int(rows[-1][k]) <= int(rows[0][k]), f"candidate regression: {k}")
    if gpu:
        fixture(work)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("name")
    parser.add_argument("--gpu", action="store_true", help="also create both PSOs and run the synthetic fixture")
    args = parser.parse_args()
    check(re.fullmatch(r"[A-Za-z0-9_-]+", args.name), "invalid run name")
    run(PRIVATE / args.name, args.gpu)
