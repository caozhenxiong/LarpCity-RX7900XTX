"""Try DXC's [loop] metadata on selected natural DXIL loops for ISA comparison."""

import argparse
from collections import defaultdict
from pathlib import Path
import re


def annotate(text, headers):
    if len(re.findall(r"^define ", text, re.M)) != 1 or not re.search(r"^define void @main\(\)", text, re.M):
        raise ValueError("expected a single numbered DXIL entry function")
    if re.search(r"^\s*(?:switch|indirectbr|invoke)\b", text, re.M):
        raise ValueError("only br/ret control flow is supported")
    lines = text.splitlines()
    successors = {0: set()}
    predecessors = defaultdict(set)
    branches = {}
    block = 0
    for i, line in enumerate(lines):
        if label := re.match(r"^; <label>:(\d+)\b", line):
            block = int(label[1])
            successors[block] = set()
        if re.match(r"^\s*br\b", line):
            targets = {int(value) for value in re.findall(r"label %(\d+)\b", line)}
            if not targets or block in branches:
                raise ValueError(f"expected one numeric branch terminator in block {block}")
            for target in targets:
                predecessors[target].add(block)
            successors[block] = targets
            branches[block] = i
    reachable = set()
    pending = [0]
    while pending:
        block = pending.pop()
        if block not in reachable:
            reachable.add(block)
            pending.extend(successors[block])
    dominance = {block: reachable.copy() for block in reachable}
    dominance[0] = {0}
    changed = True
    while changed:
        changed = False
        for block in sorted(reachable - {0}):
            preds = predecessors[block] & reachable
            allowed = {block} | set.intersection(*(dominance[p] for p in preds))
            if dominance[block] != allowed:
                dominance[block] = allowed
                changed = True
    edges = sorted((latch, header) for latch in reachable for header in successors[latch] & dominance[latch])
    if not headers:
        return text, edges

    remaining = set(headers)
    next_id = max(int(n) for n in re.findall(r"^!(\d+) =", text, re.M)) + 1
    hint_id = next_id
    annotations = [f'!{hint_id} = !{{!"llvm.loop.unroll.disable"}}']
    selected_edges = []
    for latch, header in edges:
        if header not in headers:
            continue
        i = branches[latch]
        if "!llvm.loop" in lines[i]:
            raise ValueError(f"existing loop metadata on block {latch}")
        next_id += 1
        lines[i] += f", !llvm.loop !{next_id}"
        annotations.append(f"!{next_id} = distinct !{{!{next_id}, !{hint_id}}}")
        remaining.discard(header)
        selected_edges.append((latch, header))
    if remaining:
        raise ValueError(f"no natural backedge to {sorted(remaining)}")
    return "\n".join(lines + annotations) + "\n", selected_edges


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("output", type=Path, nargs="?")
    parser.add_argument("--header", type=int, action="append", default=[])
    args = parser.parse_args()
    if args.header and (args.output is None or args.input.resolve() == args.output.resolve()):
        parser.error("provide a separate output path to add the loop hints")
    text, edges = annotate(args.input.read_text(encoding="utf-8-sig"), set(args.header))
    print("natural backedges (latch -> header):", ", ".join(f"{a} -> {b}" for a, b in edges))
    if args.header:
        args.output.write_text(text, encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
