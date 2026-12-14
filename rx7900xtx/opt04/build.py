"""Reproduce three RX 7900 XTX overrides, without writing to any install."""
from collections import Counter
from pathlib import Path
import re
import subprocess
import sys
import textwrap

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import opt02 as shadow
from opt03 import rt

ROOT = shadow.ROOT
HERE = ROOT / "rx7900xtx/local/opt04/release"
OLD = ROOT.parent / "LarpCity-RX7900XTX-Opt03/bin/shader-replace"
SHADOW = shadow.NAME.split(".")[0]
PINS = {
    SHADOW: "f7151b430b61fe170806113be5856adc02ea069cc679a3678e4cac0b87c1bed4",
    rt.POSITION: "fb45dc707aa82ee316edabc346dfd1adc42bd6bad0331c122824a62b10af4717",
    rt.PROBES: "5f390d013922204525dedabd0acafeccc7cc7ee1e16746477fe52fbceaa2b3ed",
}
# Inner to outer. Each is entered only by falling through the start.
REGIONS = (
    ("03f8c", "0468c"), ("07614", "07d14"), ("03c3c", "0468c"), ("072c4", "07d14"),
    ("02acc", "046b4"), ("06154", "07d3c"), ("026d4", "046b4"), ("05d5c", "07d3c"),
    ("01074", "046f0"), ("01020", "046f4"), ("046f8", "07d78"), ("01004", "07d78"),
)
require = shadow.require


def original(key):
    folder = shadow.OUT / "wave64" if key == SHADOW else rt.HERE / "combined"
    p = folder / f"{key}.compute.hlsl"
    require(shadow.digest(p) == PINS[key], "unexpected shader input " + key)
    return p


def tile_shader(s):
    # Both operands are comparisons of function parameters with zero. 'or'
    # evaluates both without short-circuit branches and keeps +/-0 and NaN rules.
    s = shadow.once(s, "(a == 0.0f || b == 0.0f)", "or(a == 0.0f, b == 0.0f)")
    for begin, end in REGIONS:
        marker = " // " + begin + "\n    }\n"
        require(s.count(marker) == 1, "not a block end " + begin)
        a = s.index(marker) + len(marker)
        b = s.index(f"    live = live || j_{end}; // {end}\n", a)
        body = s[a:b]
        # A false live value cannot become true inside: no earlier jump
        # targets an interior label. All assignments except joins and the
        # two wave votes are already predicated. The skipped lanes voted
        # false, so excluding them preserves the OR for every live lane.
        joins = set(re.findall(r"live = live \|\| (j_\w+);", body))
        jumps = set(re.findall(r"(j_\w+) = j_\w+ \|\|", s[:a]))
        require(not (jumps & joins), "jump into region " + begin)
        require("Barrier" not in body and body.count("Wave") == body.count("WaveActiveAnyTrue(live && vcc)"),
                "unexpected exchange " + begin)
        require(body.count("{") == body.count("}"), "unbalanced region")
        s = (s[:a] + f"    [branch] if (live) {{ // {begin}..{end}\n" +
             "".join("    " + line for line in body.splitlines(keepends=True)) + "    }\n" + s[b:])
    return s


def bins(s, start, stop, key, first, amount):
    # On Wave32 the x component covers all active lanes. Match only valid
    # keys. Each bin keeps the original lowest valid leader and one atomic.
    # Counts are integers and the return value of each add is never read.
    a = s.index(f"    uint {start};\n")
    b = s.index(stop, a)
    loop = s[a:b]
    require(loop.count(f"WaveReadLaneFirst({key})") == 1 and loop.count(".InterlockedAdd(") == 1,
            "bin loop shape")
    require(f"65535u != {key};" in s and "[WaveSize(32)]\n[numthreads(32, 1, 1)]" in s, "wave contract")
    body = loop.split(" == WaveGetLaneIndex())\n", 1)[1].split("{\n", 1)[1].split("\n                }", 1)[0]
    require(body.count(first) == 1 and body.count(amount) == 1, "bin arguments changed")
    # At the leader the matching key itself is the original 'first'.
    body = textwrap.indent(textwrap.dedent(body.replace(first, key).replace(amount, "countbits(peers)")), "            ")
    return s[:a] + f"""    if ({key} != 65535u)
    {{
        uint peers = WaveMatch({key}).x;
        if (firstbitlow(peers) == WaveGetLaneIndex())
        {{
{body}
        }}
    }}
""" + s[b:]


def rt_shader(key, s):
    # Only already-evaluated local bools and pure comparisons may be
    # evaluated eagerly. No texture loads or ray operations move.
    operand = r"(?:\(_\d+ == 0\.0f\)|_\d+)"
    pattern = rf"\(({operand}) \|\| ({operand})\) \? 0\.0f : (_\d+)"
    def eager(m):
        for var in m.groups()[:2]:
            if var.startswith("_"):
                require(re.search(rf"bool {var} = _\d+ == 0\.0f;", s), "unknown guard")
        return f"or({m[1]}, {m[2]}) ? 0.0f : {m[3]}"
    s, n = re.subn(pattern, eager, s)
    require(n == {rt.POSITION: 43, rt.PROBES: 53}[key], "legacy zero guard count")
    tail = "}\n\n[WaveSize(32)]"
    if key == rt.PROBES:
        return bins(s, "_3680", tail, "_3652", "_3682", "_3688")
    s = bins(s, "_29460", "    uint _29510;\n", "_29451", "_29462", "_29469")
    return bins(s, "_29510", tail, "_29450", "_29512", "_29519")


def effect_counts(path):
    dump = subprocess.check_output([shadow.DXC, "-dumpbin", path], text=True)
    dump = dump.replace("binary.i32(i32 40,", "umin32.i32(i32 40,")
    return Counter(re.findall(r"\bcall\b[^@\r\n]*@dx\.op\.([a-zA-Z0-9_]+)", dump))


def verify(key, before, after):
    a, x = shadow.inspect(before)
    b, y = shadow.inspect(after)
    require(a[:2] == b[:2] and x["wave"] == y["wave"], "bindings, thread group or wave width changed")
    for k in ("raw", "barrier", "stripe_atomics"):
        require(x[k] == y[k], k + " changed")
    ca, cb = effect_counts(before), effect_counts(after)
    # Compare all resource reads, atomics, writes, ray operations and votes.
    if key == SHADOW:
        # DXC reuses 15 clamped view handles across the nested blocks.
        ca.subtract({"annotateHandle": 15, "createHandleFromHeap": 15, "umin32": 15})
    else:
        n = 2 if key == rt.POSITION else 1
        require(ca["atomicBinOp"] == n and ca["rayQuery_TraceRayInline"] > 0, "ray path not found")
        ca.subtract({"waveActiveBallot": 2*n, "waveReadLaneFirst": n, "waveActiveOp": n})
        ca.update({"waveMatch": n})
    print(key, x, "->", y, "effects", ca-cb, cb-ca, flush=True)
    require(ca == cb, "unexpected DXIL calls")
    require(y["br"] < x["br"] and y["bytes"] < x["bytes"], "unexpected code expansion")


def build(keys):
    HERE.mkdir(parents=True, exist_ok=True)
    for key in keys:
        original_path = original(key)
        s = original_path.read_text(encoding="utf-8")
        new = tile_shader(s) if key == SHADOW else rt_shader(key, s)
        src = HERE / original_path.name
        src.write_bytes(new.encode("utf-8"))
        for heap, folder in ((1000000, ""), (2097152, "heap-2097152")):
            dest = HERE / folder
            dest.mkdir(exist_ok=True)
            path = dest / f"{key}.compute.dxil"
            base = OLD / folder / path.name
            if key == SHADOW:
                old = original_path.parent / folder / path.name
                shadow.compile_one(src, heap, dest)
            else:
                old = original_path.parent / f"{key}.{heap}.opt.dxil"
                rt.compile_shader(shadow.DXC, src, path, key, heap)
            require(shadow.digest(old) == shadow.digest(base), "baseline does not match installation")
            verify(key, base, path)
            print(heap, shadow.digest(path), flush=True)


if __name__ == "__main__":
    build(sys.argv[1:] or list(PINS))
