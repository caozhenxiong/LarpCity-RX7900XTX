"""Profile the reconstructed Opt67 baseline on gfx1100. No install, game or PSO writes."""
import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
import re
import runpy
import subprocess

from capture import HERE, OPT67, PRIVATE, RX, blake3, capture, check, rows
from interface import contract, noncode, root_signature

AMD = RX / "opt13/amd"
READ_RUN = runpy.run_path(str(AMD / "Report-Isa.py"))["read_run"]
FOCUS = ("915ed81ea580a276", "8bbcbda6008eaa37")


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def save(path, records):
    if records:
        with path.open("x", encoding="ascii", newline="") as f:
            writer = csv.DictWriter(f, fieldnames=list(records[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(records)


def command(folder, args):
    env = dict(os.environ, TMP=str(folder), TEMP=str(folder))
    with (folder / "tools.log").open("ab") as log:
        subprocess.run(args, cwd=folder, env=env, check=True, stdout=log, stderr=subprocess.STDOUT)


def compile_root(dxc, folder, meta, views):
    source = folder / "root.hlsl"
    source.write_text(root_signature(meta, views), encoding="ascii")
    root = folder / "root.bin"
    command(folder, [dxc, "-T", "rootsig_1_1", "-E", "ROOT_SIG", "-Fo", root, source])
    return root


def disassemble(dxc, folder, name, data, root):
    folder.mkdir(exist_ok=True)
    blob = folder / (name + ".Cs.dxil")
    blob.write_bytes(data)
    asm = blob.with_suffix(".ll")
    command(folder, [dxc, "-dumpbin", "-Fc", asm, blob])
    command(folder, [dxc, "-dumpbin", "-verifyrootsignature", root, blob])
    text = asm.read_text(encoding="utf-8-sig")
    return blob, (contract(text), noncode(data))


def live_stats(text):
    # Keep RGA's static liveness separate from the driver allocation and spills.
    (peak, allocation, request), = re.findall(
        r"Maximum # VGPR used +(\d+), VGPRs allocated by HW: +(\d+) \( *(\d+) requested\)", text)
    step, = re.findall(r"VGPR allocation granularity: +(\d+)", text)
    rows = [int(x) for x in re.findall(r"^\s*\d+ \|\s*(\d+) \|", text, re.M)]
    check(rows and max(rows) == int(peak) and int(allocation) >= int(request),
          "inconsistent RGA liveness")
    return dict(peak_live_vgpr=int(peak), requested_vgpr=int(request), allocated_vgpr=int(allocation),
                allocation_granularity=int(step), static_lines=len(rows),
                static_peak_lines=rows.count(int(peak)))


def measure(rga, folder, blob, root, wave):
    folder.mkdir()
    # Same gfx1100 DX12 path as Compare-Isa, but use the VSH1-derived CS root.
    command(folder, [rga, "-s", "dx12", "-c", "gfx1100", "--cs-blob", blob, "--rs-bin", root,
                     "--isa", "disassembly.isa", "--analysis", "statistics.csv", "--autogen-dir", folder,
                     "--livereg", "vgpr-live.txt"])
    result = READ_RUN(folder, "comp")
    check(result["target"] == "gfx1100" and result["wave"] in {"32", "64"}, "bad target or unknown wave")
    check(wave in ("unconstrained", result["wave"]), "ISA/DXIL wave mismatch")
    stats, = rows(next(folder.glob("*_statistics_comp.csv")))
    result.update(vgpr_spills=stats["VGPR_SPILLS"], sgpr_spills=stats["SGPR_SPILLS"])
    check(all(int(result[k]) >= 0 for k in ("vgpr", "sgpr", "scratch_bytes", "lds_bytes", "isa_bytes",
                                            "vgpr_spills", "sgpr_spills")), "incomplete RGA statistics")
    trace, = folder.glob("*_vgpr-live_comp.txt")
    result.update(live_stats(trace.read_text(encoding="utf-8-sig")))
    return result


def compare(key, label, baseline, test, codehash):
    metrics = ("isa_bytes", "vgpr", "sgpr", "scratch_bytes", "lds_bytes", "vgpr_spills", "sgpr_spills")
    differences = {"delta_" + k: int(test[k]) - int(baseline[k]) for k in metrics}
    return dict(shader=key, comparison=label, comparison_dxil_blake3=codehash,
                **test, **differences, same_wave=int(baseline["wave"] == test["wave"]),
                same_machine=int(baseline["machine_sha256"] == test["machine_sha256"]))


def previous_layout(work, rga, dxc, baseline):
    # Explicitly reproduce the old, *inferred* analysis signature as a
    # sensitivity check. Do not feed its numbers into the runtime baseline.
    env = dict(os.environ, OPT69_DIR=str(work), OPT69_RGA=str(rga), OPT69_DXC=str(dxc),
               OPT69_KEYS=" ".join(k + ".Cs" for k in FOCUS), OPT69_SCRIPT=str(AMD / "Compare-Isa.ps1"))
    script = """
    $ErrorActionPreference = 'Stop'
    $p = $env:OPT69_DIR
    & $env:OPT69_SCRIPT -Rga $env:OPT69_RGA -Dxc $env:OPT69_DXC -Shaders ($env:OPT69_KEYS.Split(' ')) `
        -Baseline "$p/active" -Changed "$p/translated" -Output "$p/inferred"
    """
    with (work / "inferred.log").open("wb") as log:
        subprocess.run(["pwsh", "-NoProfile", "-Command", script], cwd=work, env=env,
                       stdout=log, stderr=subprocess.STDOUT, check=True)
    result = []
    for key in FOCUS:
        runtime = next(r for r in baseline if r["shader"] == key)
        path = work / "inferred" / (key + ".Cs")
        old = READ_RUN(path / "base", "comp")
        result.append(dict(shader=key, source="inferred_root_only", root_sha256=digest(path / "root.bin"),
                           dxil_blake3=runtime["dxil_blake3"], **old))
    save(work / "inferred.csv", result)


def publish(work, baseline, comparisons):
    # Retain the fixed manifest schema used by the runtime report.
    fields = ("peak_live_vgpr", "requested_vgpr", "allocated_vgpr", "allocation_granularity",
              "static_lines", "static_peak_lines")
    traces = []
    for r in baseline + comparisons:
        stats = {key: r.pop(key) for key in fields}
        traces.append(dict(shader=r["shader"], variant=r.get("comparison", "active"),
                           machine_sha256=r["machine_sha256"], **stats))
    save(work / "liveness.csv", traces)
    save(work / "comparisons.csv", comparisons)
    save(work / "baseline.csv", baseline)


def run():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", help="fresh subdirectory under rx7900xtx/local/opt69/isa")
    parser.add_argument("--catalog", type=Path, default=PRIVATE / "tools/catalog.exe")
    parser.add_argument("--warm", type=Path, default=PRIVATE / "tools/opt67-test.exe")
    parser.add_argument("--rdts", type=Path, default=OPT67 / "tools/RDTS")
    parser.add_argument("--candidate", type=Path, help="private directory containing <shader>.Cs.dxil")
    parser.add_argument("--inferred-reference", action="store_true", help="also run Opt13 Compare-Isa for both water CS")
    args = parser.parse_args()
    check(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]{0,31}", args.run), "invalid run name")
    work = PRIVATE / args.run
    work.mkdir(exist_ok=False, parents=True)
    rdts = args.rdts.resolve()
    rga, dxc = rdts / "rga.exe", rdts / "utils/dx12/dxc/dxc.exe"
    warm, catalog = args.warm.resolve(), args.catalog.resolve()
    for file in (dxc, rga, warm, catalog):
        print(file.name, digest(file), flush=True)
    candidates = {}
    if args.candidate is not None:
        for blob in args.candidate.glob("*.dxil"):
            check(re.fullmatch("[0-9a-f]{16}[.]Cs[.]dxil", blob.name), "bad candidate name")
            candidates[blob.name[:16]] = blob
        check(candidates, "no candidate files")
    baseline, comparisons = [], []
    for info, active, original, meta, views in capture(work, catalog, warm):
        key = info["shader"]
        folder = work / key
        folder.mkdir()
        root = compile_root(dxc, folder, meta, views)
        blob, interface = disassemble(dxc, work / "active", key, active, root)
        threads, wave, model, layout = interface[0]
        metrics = measure(rga, folder / "active", blob, root, wave)
        baseline.append(dict(**info, root_sha256=digest(root), threads=threads, dxil_wave=wave,
                             model="_".join(model), layout_sha256=sha256(layout.encode("utf8")).hexdigest(),
                             **metrics))
        print(key, info["source"], metrics["wave"], metrics["vgpr"], metrics["isa_bytes"], flush=True)
        tests = []
        if info["evidence"] == "active_pair":
            tests.append(("translated", original))
        elif key in FOCUS:
            check(active == original, "missing reference for focus shader")
            disassemble(dxc, work / "translated", key, original, root)
        if key in candidates:
            tests.append(("candidate", candidates.pop(key).read_bytes()))
        for label, data in tests:
            other, reflected = disassemble(dxc, work / label, key, data, root)
            check(reflected == interface, f"{key} {label} DXIL interface changed")
            measured = measure(rga, folder / label, other, root, wave)
            comparisons.append(compare(key, label, metrics, measured, blake3(data)))
    check(not candidates, "candidate outside sampled baseline")
    check(set(FOCUS) <= {r["shader"] for r in baseline}, "missing focus shaders")
    if args.inferred_reference:
        previous_layout(work, rga, dxc, baseline)
    publish(work, baseline, comparisons)
    print("Baseline", len(baseline), "Comparisons", len(comparisons))


if __name__ == "__main__":
    run()
