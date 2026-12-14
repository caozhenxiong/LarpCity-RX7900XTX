"""Prototype narrower structured results from read-only DXIL raw buffer loads."""

import argparse
from collections import Counter, defaultdict
from pathlib import Path
import re

RAW_SRV = re.compile(
    r"^\s*(%\d+) = call %dx\.types\.Handle @dx\.op\.annotateHandle\("
    r"i32 216, %dx\.types\.Handle %\d+, %dx\.types\.ResourceProperties \{ i32 11, i32 0 \}\)$"
)
LOAD = re.compile(
    r"^\s*(%\d+) = call %dx\.types\.ResRet\.f32 @dx\.op\.rawBufferLoad\.f32\("
    r"i32 139, %dx\.types\.Handle (%\d+), i32 [^,]+, i32 undef, i8 (\d+), i32 4\)\s*$"
)
EXTRACT = re.compile(r"^\s*%\d+ = extractvalue %dx\.types\.ResRet\.f32 (%\d+), (\d+)\s*$")


def narrow(text):
    if len(re.findall(r"^define ", text, re.M)) != 1:
        raise ValueError("expected a single DXIL function with numbered SSA values")
    lines = text.splitlines(keepends=True)
    code = [line.partition(";")[0].rstrip() for line in lines]
    uses = Counter(value for line in code for value in re.findall(r"%\d+\b", line))
    raw_srvs = set()
    extracts = defaultdict(list)
    for line in code:
        if match := RAW_SRV.fullmatch(line):
            raw_srvs.add(match[1])
        if match := EXTRACT.fullmatch(line):
            extracts[match[1]].append(int(match[2]))
    changes = Counter()
    for i, line in enumerate(code):
        match = LOAD.fullmatch(line)
        if match is None or match[2] not in raw_srvs:
            continue
        value, _, mask_text = match.groups()
        fields = extracts[value]
        if not fields or len(fields) != uses[value] - 1 or max(fields) >= 4:
            continue
        mask = int(mask_text)
        needed = (1 << (max(fields) + 1)) - 1
        if mask != needed and needed & mask == needed:
            start, end = match.span(3)
            lines[i] = lines[i][:start] + str(needed) + lines[i][end:]
            changes[mask, needed] += 1
    return "".join(lines), changes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    if args.input.resolve() == args.output.resolve():
        parser.error("use a separate output path")
    result, changes = narrow(args.input.read_text(encoding="utf-8-sig"))
    args.output.write_text(result, encoding="utf-8", newline="\n")
    print(f"{args.input.name}: changed {sum(changes.values())} read-only loads, {dict(changes)}")


if __name__ == "__main__":
    main()
