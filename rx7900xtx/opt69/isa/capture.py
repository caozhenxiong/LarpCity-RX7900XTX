"""Derive active Opt67 CS inputs from an isolated, empty cache and a real log."""
from collections import Counter, defaultdict
from pathlib import Path
import csv
import math
import os
import re
import runpy
import shutil
import struct
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
RX = HERE.parents[1]
ROOT = RX.parent
PRIVATE = RX / "local/opt69/isa"
OPT67 = ROOT.parent / "LarpCity-RX7900XTX-Opt67"
VALIDATION = ROOT.parent / "LarpCity-RX7900XTX-Opt69/checks/validation"
blake3 = runpy.run_path(str(RX / "opt30/Audit-Compute.py"))["blake3"]


def check(ok, message):
    if not ok:
        raise ValueError(message)


def rows(path):
    with path.open(encoding="utf-8-sig", newline="") as f:
        return list(csv.DictReader(f))


def select(profile):
    windows, costs, seen = {}, Counter(), defaultdict(set)
    for row in rows(profile):
        if row["queue"] != "0" or row["status"] != "observed":
            continue
        shader, window, n = row["shader"], row["window"], int(row["frames"])
        check(windows.setdefault(window, n) == n and n > 0, "bad sample denominator")
        if row["stage"] != "compute":
            continue
        check(re.fullmatch("[a-f0-9]{16}", shader), "invalid shader key")
        value = float(row["windowMs"])
        check(math.isfinite(value) and value >= 0, "invalid GPU duration")
        seen[shader].add(window)
        costs[shader] += value
    check(costs, "no observed compute samples")
    return sum(windows.values()), costs, {k: sum(windows[w] for w in v) for k, v in seen.items()}


def retranslate(work, keys, catalog, warm, validation=VALIDATION):
    """Run only warm_opt03_catalog. It rejects cache roots within the checkout."""
    check(validation.resolve() == validation.absolute() and validation.is_dir(),
          "expected a private validation directory outside the checkout")
    out = work / "translations.csv"
    with tempfile.TemporaryDirectory(dir=validation, prefix="isa-temp-") as scratch:
        cache = Path(scratch).resolve()
        check(cache.parent == validation and cache.name.startswith("isa-temp-"), "invalid cache sandbox")
        (cache / "shaders").mkdir()
        (cache / "pipelines").mkdir()
        index = subprocess.check_output([catalog, OPT67 / "cache/pipelines/created-shaders.bin",
                                         cache / "pipelines/created-shaders.bin", *keys], text=True)
        full = {line[:16]: line for line in index.splitlines()}
        check(set(full) == set(keys) and all(re.fullmatch("[a-f0-9]{64}", h) for h in full.values()),
              "guest list mismatch")
        env = {k: v for k, v in os.environ.items() if not k.startswith(("LARP_", "RX_SHADER_"))}
        env.update(OPT03_CACHE_ROOT=str(cache), RX_SHADER_REPORT=str(out), TMP=scratch, TEMP=scratch)
        log = subprocess.check_output([warm, "--exact", "pipeline::created::opt03_warm::warm_opt03_catalog",
                                       "--ignored", "--nocapture", "--test-threads=1"],
                                      env=env, cwd=cache, stderr=subprocess.STDOUT, text=True)
        (work / "translation.log").write_text(log, encoding="utf8")
        check(f"catalog jobs={len(keys)} hits=0 misses={len(keys)} unsupported=0 " in log,
              "unclean or incomplete translation")
        shutil.copytree(cache / "shaders", work / "shaders")
    return full


def verify_cache(work, keys):
    records = rows(work / "translations.csv")
    by_digest = {row["dxil"]: row for row in records}
    check(len(records) == len(keys) == len(by_digest), "ambiguous DXIL")
    result = {}
    for file in (work / "shaders").glob("*/*"):
        original = OPT67 / "cache/shaders" / file.parent.name / file.name
        raw = file.read_bytes()
        check(raw == original.read_bytes(), "Opt67 cache entry mismatch")
        tag, stage, size = struct.unpack_from("<4sII", raw)
        check((tag, stage) == (b"VSH1", 7), "expected VSH1 CS")
        code = raw[12:12 + size]
        digest = blake3(code)
        row = by_digest[digest]
        shader = row["id"][:-2]
        check(row["stage"] == "Cs" and row["id"] == shader + "-0" and int(row["bytes"]) == size,
              "invalid translator record")
        check(shader not in result and shader in keys, "unexpected or repeated shader")
        result[shader] = (code, raw[12 + size:], row)
    check(set(result) == set(keys), "incomplete translation set")
    return result


def selection(shader, original, log):
    """Distinguish an OptN active record, regular replacement and cache evidence."""
    folder = OPT67 / "bin/shader-replace"
    filename = shader + ".compute.dxil"
    files = sorted(folder.rglob(filename))
    opts = set(re.findall(r"Opt(\d+) active hash=" + shader + r" metadata=preserved\b", log))
    regular = [line for line in log.splitlines() if 'shader replaced hash="' + shader + '"' in line]
    check(not (opts and regular) and len(opts) <= 1 and
          "original retained hash=" + shader not in log, "conflicting replacement records")
    if opts:
        version, = opts
        src = {"24": "opt24.rs", "38": "opt38/pairs.rs",
               "47": "opt38/pairs47.rs", "55": "opt38/pairs55.rs"}[version]
        pairs = (ROOT / "crates/larp-gpu/src/shader_replace" / src).read_text(encoding="utf8")
        (before, after), = re.findall('"' + shader + r'",\s*"([a-f0-9]{64})",\s*"([a-f0-9]{64})"', pairs)
        data = (folder / ("opt" + version) / filename).read_bytes()
        check(before == original and blake3(data) == after, "audited pair digest mismatch")
        return "opt" + version, "active_pair", data, []
    if regular:
        data = (folder / filename).read_bytes()
        expected = f'size={len(data)} blake3={blake3(data)[:16]} '
        for line in regular:
            check(expected in line and 'digest="kept"' in line and
                  'stage="compute"' in line and ("shader-replace\\" + filename + " ") in line,
                  "unrecognized replacement path, DXIL or digest repair")
        check(not (folder / filename).with_suffix(".interface").exists(), "unsupported interface sidecar")
        sidecar = (folder / filename).with_suffix(".views")
        views = [line.split() for line in sidecar.read_text(encoding="utf8").splitlines()
                 if line.strip() and not line.startswith("#")]
        return "replacement", "logged_prefix", data, views
    check(not files, "missing active evidence for installed replacement")
    return "translated", "cache_replay", None, []


def capture(work, catalog, warm):
    prefix = OPT67 / "logs/play-Opt67-Diagnose"
    log = re.sub(r"\x1b\[[0-9;]*m", "", prefix.with_suffix(".log").read_text(encoding="utf8"))
    frames, costs, coverage = select(prefix.with_suffix(".gpu55.csv"))
    keys = [h for h, _ in costs.most_common() if coverage[h] == frames][:12]
    check(len(keys) == 12, "insufficient full-window compute samples")
    full = retranslate(work, keys, catalog, warm)
    verified = verify_cache(work, keys)
    for key in keys:
        code, meta, row = verified[key]
        source, evidence, override, views = selection(key, row["dxil"], log)
        resolved = override if override is not None else code
        info = dict(shader=key, source=source, evidence=evidence, dxil_blake3=blake3(resolved),
                    guest_blake3=full[key], translated_blake3=row["dxil"],
                    translated_interface_blake3=row["interface"], profile_frames=frames,
                    ranked_ms_per_frame=round(costs[key] / frames, 6))
        yield info, resolved, code, meta, views
