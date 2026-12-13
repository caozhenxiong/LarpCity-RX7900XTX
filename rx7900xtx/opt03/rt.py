"""Generate local ray-tracing shader variants without editing the source tree."""

import argparse
import os
from pathlib import Path
import re
import subprocess


ROOT = Path(__file__).resolve().parents[2]
HERE = ROOT / "rx7900xtx" / "local" / "opt03" / "rt"
SHADERS = ROOT / "shaders" / "replace"
POSITION = "6d7fe7745ab9c6d8"
PROBES = "f22a76fcb967ee59"
SOURCES = {
    POSITION: ROOT / "rx7900xtx" / "local" / "perf3" / f"{POSITION}.compute.hlsl",
    PROBES: SHADERS / f"{PROBES}.compute.hlsl",
}
LANE_MASK_COUNT = (
    "countbits((WaveGetLaneIndex() >= 32u) ? 4294967295u : "
    "((1u << (WaveGetLaneIndex() & 31u)) - 1u))"
)
FIRST_LANE = (
    "    uint _159 = WaveReadLaneFirst(gl_LocalInvocationIndex);\n"
    "    uint _165 = ((_159 & 4294967264u) + WaveGetLaneIndex()) % 32u;"
)
SQUARES = {
    "_564": "_367", "_929": "_658", "_1591": "_1486", "_2531": "_2528",
    "_2594": "_2591", "_2658": "_2655", "_2720": "_2717", "_3047": "_3043",
    "_3112": "_3108", "_3178": "_3174", "_3242": "_3238",
}


def simplify_lane_index(shader, source):
    if not re.search(r"^\[WaveSize\(32\)\]\s*\[numthreads\(32, 1, 1\)\]", source, re.M):
        raise ValueError(f"{shader}: expected one 32-lane wave per group")
    expected = {POSITION: 7, PROBES: 5}[shader]
    if source.count(LANE_MASK_COUNT) != expected:
        raise ValueError(f"{shader}: unexpected number of lane-mask expressions")
    # For i in [0, 31], ((1 << i) - 1) has exactly i bits set.
    source = source.replace(LANE_MASK_COUNT, "WaveGetLaneIndex()")
    if shader == POSITION:
        if source.count(FIRST_LANE) != 1 or len(re.findall(r"\b_159\b", source)) != 2:
            raise ValueError("6d7f: first-lane value has changed")
        # The first-lane term is a multiple of 32, so it vanishes modulo 32.
        source = source.replace(FIRST_LANE, "    uint _165 = WaveGetLaneIndex();")
    return source


def simplify_probe_squares(source):
    for result, operand in SQUARES.items():
        if source.count(f"precise float {result} = {operand} * {operand};") != 1:
            raise ValueError(f"f22a: {result} is no longer the expected precise square")
        expression = re.compile(rf"(?P<guard>\({operand} == 0\.0f\)|_\d+) \? 0\.0f : {result}\b")
        uses = list(expression.finditer(source))
        if len(uses) != 1:
            raise ValueError(f"f22a: unexpected zero guard for {result}")
        guard = uses[0]["guard"]
        if guard.startswith("_") and source.count(f"bool {guard} = {operand} == 0.0f;") != 1:
            raise ValueError(f"f22a: {guard} no longer tests the square's own operand")
        # x*x already returns +0 for either signed zero. Keep the multiplication and its precision.
        source = expression.sub(result, source, count=1)
    return source


def compile_shader(dxc, source, output, shader, heap_size):
    flags = ["-nologo", "-T", "cs_6_6", "-E", "main", "-HV", "2021", "-O3",
             "-Qstrip_reflect", "-Qstrip_debug", "-I", str(SHADERS), f"-DLARP_VIEW_HEAP_SIZE={heap_size}u"]
    if shader == POSITION:
        flags.append("-DLARP_SKIP_RT_POSITION_COUNTS=1")
    subprocess.run([str(dxc), *flags, str(source), "-Fo", str(output)], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--variant", choices=("lane", "squares", "combined"), default="combined")
    parser.add_argument("--dxc", type=Path, help="also compile base and candidate in both heap layouts")
    options = parser.parse_args()
    generated = HERE / options.variant
    generated.mkdir(parents=True, exist_ok=True)
    for shader, baseline in SOURCES.items():
        if shader == POSITION and options.variant == "squares":
            continue
        source = baseline.read_text(encoding="utf-8")
        if options.variant in ("lane", "combined"):
            source = simplify_lane_index(shader, source)
        if shader == PROBES and options.variant in ("squares", "combined"):
            source = simplify_probe_squares(source)
        candidate = generated / baseline.name
        candidate.write_bytes(source.encode("utf-8"))
        print(candidate.relative_to(HERE))
        if options.dxc:
            for heap_size in (1000000, 2097152):
                for label, path in (("base", baseline), ("opt", candidate)):
                    output = generated / f"{shader}.{heap_size}.{label}.dxil"
                    compile_shader(options.dxc, path, output, shader, heap_size)


if __name__ == "__main__":
    main()
