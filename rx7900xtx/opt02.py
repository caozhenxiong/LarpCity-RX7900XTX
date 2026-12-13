"""Build a local Opt02 shadow overlay for both view heaps. Never install automatically."""

from __future__ import annotations

import collections
import hashlib
import os
from pathlib import Path
import re
import subprocess
from verify_opt02 import check_products, prove

ROOT = Path(__file__).resolve().parents[1]
NAME = "191ecaed66eea3b1.compute"
SOURCE = ROOT / "rx7900xtx/local/perf3" / (NAME + ".hlsl")
OUT = ROOT / "rx7900xtx/local/opt02/release"
DXC = Path(os.environ["ProgramFiles(x86)"]) / "Windows Kits/10/bin/10.0.26100.0/x64/dxc.exe"
EXPECTED = {
    1000000: "4326b2151be48f81dc9eb3c1a8e40c004325de34d92402b559f2e22e3ced5c05",
    2097152: "2944fc847aec965b5ac83f0c709e0316ae057c86dc3b1d3a34da34867db81cf0",
}


def require(check, msg):
    if not check:
        raise ValueError(msg)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def once(source, needle, replacement):
    require(source.count(needle) == 1, "expected exactly once: " + needle)
    return source.replace(needle, replacement)


# 0x003e0..005e4. v27 has already been masked to five bits. These constants
# are the final v17 at 0x005ec, indexed by code, not by comparison order.
FLAGS = (
    0,
    1,
    4,
    2,
    0x40,
    0x10,
    0x80,
    8,
    0x1000,
    0x200,
    0x4000,
    0x8000,
    0x18000,
    5,
    0x8001,
    0x18001,
    3,
    0x1001,
    0x0C,
    0x2C,
    0x0A,
    0x422,
    0x622,
    0x240,
    0x8040,
    0x8200,
    0x21000,
    0x21010,
    0x40000,
    0x2020,
    0,
    0,
)


def classify(s):
    start = s.index("        ex = ex && (0x0u != v27); // 003e0")
    after = s.index("    if (live) {\n        ex = m0; // 005ec", start)
    code = s[start:after]
    # Parse the original compare order, which tests codes 28,29 before 13.
    tests = []
    result = 0
    prior = 0
    saved = {}
    for line in code.splitlines():
        value = re.search(r"if \(ex\) v17 = (0x[0-9a-f]+)u;", line)
        test = re.search(r"ex = ex && \((0x[0-9a-f]+)u != v27\)", line)
        mask = re.search(r"(m\d+) = ex;", line)
        if value:
            result = int(value[1], 16)
        if test:
            selector = int(test[1], 16)
            tests.append((selector, result))
            prior |= 1 << selector
        if mask:
            saved[mask[1]] = prior
    require(len(tests) == 28 and len(saved) == 27, "unexpected material ladder")
    require("v27 = 0x1fu & v11;" in s[:start] and "v17 = vcc ? v6 : 0x21000u;" in code, "material range")
    # v6, vcc and ex are overwritten on rejoin before being read. The
    # predicate assignments below preserve even masks DXC later eliminates.
    for key in range(32):
        fallback = 0x21000 if key == 26 else 0x21010 if key == 27 else 0
        expected = next((value for sel, value in tests if key == sel), fallback)
        require(FLAGS[key] == expected, f"lookup mismatch at {key}")
        active = True
        for (sel, _), prefix in zip(tests, saved.values()):
            active &= key != sel
            require(active == ((prefix & (1 << key)) == 0), f"mask mismatch at {key}")
    table = "static const uint material_flags[32] = {\n"
    for i in range(0, 32, 8):
        table += "    " + ", ".join(f"0x{v:x}u" for v in FLAGS[i : i + 8]) + ",\n"
    s = (
        s[:start]
        + (
            "        // The compare ladder at 003e0..005e4, indexed by v27 (003d0).\n"
            "        if (ex) {\n"
            "            v17 = material_flags[v27];\n"
            "            uint material_bit = 1u << v27;\n"
            + "".join(
                f"            {mask} = (material_bit & 0x{prefix:x}u) == 0u;\n"
                for mask, prefix in saved.items()
            )
            + "        }\n    }\n"
        )
        + s[after:]
    )
    return once(s, "\n[numthreads(256, 1, 1)]", "\n" + table + "};\n\n[numthreads(256, 1, 1)]")


def regions(s):
    # A forward skip around one closed region is equivalent to a native
    # conditional. Do not move an exchange or change its participants.
    lines = s.splitlines()
    labels, edges = {}, collections.defaultdict(list)
    for n, line in enumerate(lines):
        target = re.fullmatch(r"    live = live \|\| (j_\w+); // \w+", line)
        jump = re.fullmatch(r"        (j_\w+) = \1 \|\| \((!\w+|true)\); live = !\(\2\); // (\w+)", line)
        if target:
            labels[target[1]] = n
        if jump:
            edges[jump[1]].append((n, jump[2], jump[3]))
    require(sum(map(len, edges.values())) == s.count("; live = !("), "unrecognized jump")
    arcs = [(n, labels.get(label, len(lines))) for label, js in edges.items() for n, _, _ in js]
    changed = 0
    for label, jumps in edges.items():
        if label not in labels or len(jumps) != 1:
            continue
        start, cond, pc = jumps[0]
        stop = labels[label]
        if not cond.startswith("!") or stop <= start or stop - start > 1000:
            continue
        if any(lo < start < hi < stop or start < lo < stop < hi for lo, hi in arcs):
            continue
        if any(re.search(r"Barrier|WaveActive|wave_flags|wave_any", line) for line in lines[start:stop]):
            continue
        require(lines[start + 1] == "    }", f"branch at {pc} must end its block")
        # No jump enters the body and none leaves it. Live on exit equals
        # live on entry whether or not the branch was taken.
        lines[start] = "    }"
        lines[start + 1] = f"    if (live && {cond[1:]}) {{ // {pc}..{label[2:]}"
        lines[stop] = "    } // end conditional"
        changed += 1
    require(changed == 136, "closed forward region count")
    # Indent the new scopes without touching the lifted instructions.
    indent = 0
    formatted = []
    for line in lines:
        if line.startswith("    if (live && ") and ".." in line and " // " in line:
            formatted.append(indent * "    " + line)
            indent += 1
        elif line == "    } // end conditional":
            indent -= 1
            formatted.append(indent * "    " + "    }")
        else:
            formatted.append(indent * "    " + line if line else "")
    require(indent == 0, "unclosed conditional")
    return "\n".join(formatted) + "\n"


def math_ops(s):
    # Both signs of zero square to +0. For a nonzero input (including
    # infinities and NaNs) mul_legacy already returns its precise product.
    s, n = re.subn(r"mul_legacy\((asfloat\(v\d+\)), \1\)", r"fmul(\1, \1)", s)
    require(n == 42, "same operand square count")
    lines = s.splitlines()
    count = 0
    for i, line in enumerate(lines):
        hit = re.search(r"mul_legacy\(0.00392156886f, asfloat\((v\d+)\)\)", line)
        if not hit:
            continue
        x = hit[1]
        pred = next(j for j in range(i - 1, -1, -1) if re.search(r"\b" + x + r" = ", lines[j]))
        require(
            re.search(r"if \(ex\) " + x + r" = asuint\(float\(v\d+ & 0xffu\)\);", lines[pred]),
            "missing byte extraction",
        )
        require(
            not any(re.search(r"\bex = |live =|^\s*\}", w) for w in lines[pred:i]), "byte normalization mask"
        )
        lines[i] = line.replace("mul_legacy(", "fmul(")
        count += 1
    require(count == 12, "byte normalization count")
    return "\n".join(lines) + "\n"


def wave64(s):
    """Separate RX 7900 XTX overlay. Keep the portable version as a reference."""
    s = once(
        s,
        "// The two group words of each exchange (one per console wave).\ngroupshared uint wave_flags[8];",
        "// One 64-pixel stripe per hardware wave.\ngroupshared uint stripe_counter;",
    )
    s = once(s, "\n[numthreads(256, 1, 1)]", "\n[WaveSize(64)]\n[numthreads(256, 1, 1)]")
    s = once(
        s,
        "uint gi : SV_GroupIndex)\n{",
        """uint physical_id : SV_GroupIndex)
{
    // The four hardware waves may run in any order. Assign each one a
    // unique console stripe rather than assuming physical lane ordering.
    if (physical_id == 0u) stripe_counter = 0u;
    GroupMemoryBarrierWithGroupSync();
    uint stripe = 0;
    if (WaveIsFirstLane()) InterlockedAdd(stripe_counter, 64u, stripe);
    uint gi = WaveReadLaneFirst(stripe) + WaveGetLaneIndex();""",
    )
    start = s.index("    // The words of the two exchanges")
    s = s[:start] + s[s.index("    if (live)", start) :]
    for index in (0, 1):
        start = s.index(f"    // ---- exchange {index}:")
        end = s.index("    if (live) {", start)
        require(
            s[start:end].count("GroupMemoryBarrierWithGroupSync();") == 1, "expected one top-level exchange"
        )
        # No divergent condition around this vote. Inactive console
        # lanes must still participate, contributing false.
        s = s[:start] + f"    bool wave_any{index} = WaveActiveAnyTrue(live && vcc);\n" + s[end:]
    require("wave_flags[" not in s and s.count("WaveActiveAnyTrue(live && vcc)") == 2, "residual exchange")
    return s.replace(
        "All three group barriers remain unconditional.",
        "Wave64 uses two wave votes and a single stripe setup barrier.",
    )


def compile_one(src, heap, folder):
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / (NAME + ".dxil")
    subprocess.run(
        [
            DXC,
            "-nologo",
            "-T",
            "cs_6_6",
            "-E",
            "main",
            "-HV",
            "2021",
            "-O3",
            f"-DLARP_VIEW_HEAP_SIZE={heap}u",
            "-I",
            ROOT / "shaders/replace",
            "-Qstrip_reflect",
            "-Qstrip_debug",
            src,
            "-Fo",
            path,
        ],
        check=True,
    )
    return path


def inspect(path):
    text = subprocess.check_output([DXC, "-dumpbin", path], text=True, encoding="utf-8")
    bindings = re.search(r"^; Resource Bindings:\n(.*?)^target datalayout", text, re.S | re.M)[1]
    group = re.findall(r"^; NumThreads=.*$", text, re.M)
    calls = collections.Counter(re.findall(r"\bcall\b[^@\r\n]*@dx\.op\.(\w+)", text))
    stores = {
        k: v
        for k, v in calls.items()
        if re.match(".*Store|atomic.*|.*[sS]ample.*|texture.*|barrier|wave.*", k)
    }
    stats = dict(
        wave=re.findall(r"^; WaveSize=(\d+)$", text, re.M),
        stripe_atomics=text.count("atomicrmw add i32 addrspace(3)"),
        bytes=path.stat().st_size,
        br=text.count("  br i1 "),
        phi=text.count(" = phi "),
        instructions=len(re.findall(r"^  %\d+ = ", text, re.M)),
        raw=calls["rawBufferLoad"],
        barrier=calls["barrier"],
    )
    return (bindings, group, stores), stats


def build():
    require(
        digest(SOURCE) == "80b89db4b3531a99bde79c2bf0bdd25569d0d18a522a000b4223ee60fe2297d9",
        "Use the pinned Perf3 shader, not the unmodified source tree version",
    )
    old = SOURCE.read_text(encoding="utf-8")
    classified = classify(old)
    check_products()
    linear = math_ops(classified)
    updated = regions(linear)
    prove(linear, updated)
    # Correct the introductory notes without replacing the original
    # account of the translation and its numerical limits.
    updated = once(
        updated,
        "// The code: the console program",
        """// Opt02: 003e0..005e4 is a lookup. Single-entry forward skips with
// a unique join and no crossing control edges or barrier use nested
// conditionals. All three group barriers remain unconditional.
// The original lifting below describes the input to this transformation.
// The code: the console program""",
    )
    updated = once(
        updated,
        "v_mul_legacy_f32 (717) keeps its tests:",
        "v_mul_legacy_f32 keeps its tests except for squares and 8-bit unorm scales:",
    )
    for mode, text in [("baseline", old), ("opt02", updated), ("wave64", wave64(updated))]:
        folder = OUT / mode
        folder.mkdir(parents=True, exist_ok=True)
        src = folder / (NAME + ".hlsl")
        src.write_text(text, encoding="utf-8", newline="\n")
        for heap, pin in EXPECTED.items():
            sub = "" if heap == 1000000 else "heap-2097152"
            path = compile_one(src, heap, folder / sub)
            baseline = OUT / "baseline" / sub / path.name
            require(digest(baseline) == pin, f"original DXIL not reproduced for heap {heap}")
            sig, stats = inspect(path)
            if mode != "baseline":
                orig, previous = inspect(baseline)
                if mode == "wave64":
                    require(
                        stats["wave"] == ["64"] and stats["stripe_atomics"] == 1,
                        "expected a 64-lane wave and one stripe allocation",
                    )
                    # Each assembly-level exchange replaces one group barrier
                    # with one wave vote. Other resource effects must match.
                    orig[2].update(
                        barrier=1, waveAnyTrue=3, waveIsFirstLane=2, waveReadLaneFirst=1, waveGetLaneIndex=1
                    )
                require(sig == orig, "resource bindings, group size or side effects changed")
                require(stats["raw"] == previous["raw"], "load count changed")
                require(stats["br"] < previous["br"] and stats["bytes"] < previous["bytes"], "no reduction")
            print(mode, heap, stats, digest(path), flush=True)


if __name__ == "__main__":
    build()
