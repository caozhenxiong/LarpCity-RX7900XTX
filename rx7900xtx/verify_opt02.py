"""Check branch reachability in the before/after shadow code without a GPU."""

from functools import cache
import re
import struct


# A tiny reduced ordered binary decision diagram. Each PC is an independent
# Boolean (its fallthrough predicate). Treating them as independent permits
# more paths than real inputs can take. IDs 0 and 1 are the terminal nodes.
class Predicates:
    def __init__(self):
        self.nodes = [(1 << 30, 0, 0), (1 << 30, 1, 1)]

    @cache
    def node(self, pc, no, yes):
        if no == yes:
            return no
        self.nodes.append((pc, no, yes))
        return len(self.nodes) - 1

    @cache
    def invert(self, i):
        if i < 2:
            return 1 - i
        pc, no, yes = self.nodes[i]
        return self.node(pc, self.invert(no), self.invert(yes))

    @cache
    def both(self, a, b):
        if a == b or a == 1 or b == 0:
            return b
        if b == 1 or a == 0:
            return a
        x, an, ay = self.nodes[a]
        y, bn, by = self.nodes[b]
        if x < y:
            bn = by = b
        elif y < x:
            an = ay = a
        return self.node(min(x, y), self.both(an, bn), self.both(ay, by))

    def either(self, a, b):
        return self.invert(self.both(self.invert(a), self.invert(b)))


def paths(source, pred):
    """Trace every unchanged statement between the material join and tile mark."""
    live = pred.node(0x13C, 0, 1)  # in bounds
    gate = [1]
    pending = {}
    statements = []
    branches = {}
    first = source.index("    if (live) {\n        ex = m0; // 005ec")
    last = source.index("    bool mark = live && scc;")
    for raw in source[first:last].splitlines():
        line = raw.strip()
        if not line or line.startswith("//"):
            continue
        if line == "if (live) {":
            gate.append(pred.both(gate[-1], live))
        elif line == "}":
            gate.pop()
        elif m := re.fullmatch(r"if \(live && (\w+)\) \{ // (\w+)\.\.(\w+)", line):
            cond, pc, dest = m.groups()
            branches[pc] = (cond, dest)
            keep = pred.node(int(pc, 16), 0, 1)
            gate.append(pred.both(gate[-1], pred.both(live, keep)))
        elif m := re.fullmatch(r"j_(\w+) = j_\1 \|\| \((!\w+|true)\); live = !\(\2\); // (\w+)", line):
            dest, cond, pc = m.groups()
            branches[pc] = (cond.removeprefix("!"), dest)
            keep = 0 if cond == "true" else pred.node(int(pc, 16), 0, 1)
            skip = pred.both(gate[-1], pred.invert(keep))
            pending[dest] = pred.either(pending.get(dest, 0), skip)
            live = pred.both(live, pred.invert(skip))
        elif m := re.fullmatch(r"live = live \|\| j_(\w+); // \1", line):
            live = pred.either(live, pred.both(gate[-1], pending.pop(m[1])))
        else:
            if ("live" in line and "wave_flags" not in line) or line.count("{") != line.count("}"):
                raise ValueError("unhandled statement: " + line)
            mask = pred.both(gate[-1], live) if "wave_flags" in line else gate[-1]
            statements.append((line, mask))
    if gate != [1] or pending:
        raise ValueError("unclosed jump region")
    return branches, statements, live


def prove(before, after):
    pred = Predicates()
    a = paths(before, pred)
    b = paths(after, pred)
    if a[0] != b[0] or len(a[1]) != len(b[1]) or a[2] != b[2]:
        raise ValueError("predicate, length or exit mismatch")
    for old, new in zip(a[1], b[1]):
        if old != new:
            raise ValueError(f"control predicate changed at {old} vs {new}")
    print(f"Checked {len(a[0])} jump conditions, {len(a[1])} statement guards and final live mask.")


def check_products():
    import math

    def bits(f):
        try:
            return struct.pack("<f", f)
        except OverflowError:
            return struct.pack("<f", math.inf)

    def single(b):
        return struct.unpack("<f", b)[0]

    def compare(a, b):
        v = bits(a * b)
        old = bits(0.0) if a == 0.0 or b == 0.0 else v
        if old != v:
            raise ValueError(f"different zero result for {a}, {b}")

    for n in range(256):
        compare(float(n), single(bits(0.00392156886)))
    for exponent in range(256):
        for mantissa in (0, 1, 0x3FFFFF, 0x400000, 0x7FFFFE, 0x7FFFFF):
            for sign in (0, 1):
                n = (sign << 31) | (exponent << 23) | mantissa
                f = single(struct.pack("<I", n))
                compare(f, f)
    print(
        "Checked 256 unsigned bytes and 3072 square inputs including signed zeros, subnormals, infinities and NaNs."
    )
