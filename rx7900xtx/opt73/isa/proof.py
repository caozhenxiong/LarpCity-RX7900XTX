"""Check the limited integer address changes on the serialized DXIL (DXC dump)."""
import re

REF = re.compile(r"%\d+\b")
# Accept only total i32 operations. In particular, no nsw/nuw, division,
# dynamic shift, floating-point, memory, resource, or wave operation.
ADD = re.compile(r"add i32 (%\d+), (-?\d+)")
UMIN = re.compile(r"call i32 @dx.op.binary.i32\(i32 40, i32 (%\d+), i32 2147483584\)")
SHL = re.compile(r"shl i32 (%\d+), 2")
SMALL = re.compile(r"call i32 @dx.op.binary.i32\(i32 40, i32 %\d+, i32 2097151\)")
LSHR = re.compile(r"lshr i32 (%\d+), 5")


def canonical(text):
    """Normalize SSA numbering. Keep every opaque operation in its original block.

    Pure adds and UMin can be substituted at each consumer. A table UMin on either
    (u32 >> 5) << 2 or UMin(u32, 2097151) << 2 is redundant. Their largest
    values are respectively 0x1ffffffc and 0x007ffffc.
    Bind phi/back-edge references to the numbered anchors before substitution.
    """
    prefix, body = text.split("define void @main() {")
    body, suffix = body.split("\n}", 1)
    names = {"%0": "entry"}
    pure, opaque, definitions = {}, [], {}
    for line in body.splitlines():
        if label := re.match(r"^; <label>:(\d+)\s", line):
            names["%" + label[1]] = f"@{len(opaque)}"
            opaque.append("<block>")
            continue
        line = line.split(";", 1)[0].strip()
        if not line:
            continue
        if result := re.fullmatch(r"(%\d+) = (.*)", line):
            name, line = result.groups()
            definitions[name] = line
            if ADD.fullmatch(line) or UMIN.fullmatch(line):
                pure[name] = line
                continue
            names[name] = f"@{len(opaque)}"
        opaque.append(line)

    def expand(match):
        key = match[0]
        if key in names:
            return names[key]
        line = pure[key]
        if cap := UMIN.fullmatch(line):
            left = SHL.fullmatch(definitions.get(cap[1], ""))
            bound = definitions.get(left[1], "") if left else ""
            if LSHR.fullmatch(bound) or SMALL.fullmatch(bound):
                return names[cap[1]]
        return "(" + REF.sub(expand, line) + ")"

    header = [line for line in prefix.splitlines() if line and not line.startswith(";")]
    return header + [REF.sub(expand, line) for line in opaque] + [suffix]


def verify(original, candidate):
    baseline, trial = canonical(original), canonical(candidate)
    if baseline != trial:
        at = next((n for n, (left, right) in enumerate(zip(baseline, trial)) if left != right),
                  min(len(baseline), len(trial)))
        raise ValueError(f"dataflow mismatch at anchor {at}")
    return len(baseline)
