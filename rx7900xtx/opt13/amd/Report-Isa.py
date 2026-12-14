"""Summarize paired AMD DX12 RGA disassembly and static resource statistics."""

import argparse
from collections import Counter
import csv
from hashlib import sha256
from pathlib import Path
import re
import sys


def read_run(run, stage):
    stats_path, = run.glob(f"*_statistics_{stage}.csv")
    isa_path, = run.glob(f"*_disassembly_{stage}.isa")
    with stats_path.open(encoding="utf-8-sig", newline="") as stream:
        stats, = csv.DictReader(stream)
    text = isa_path.read_text(encoding="utf-8-sig")
    wave = re.search(r"UC_VERSION_W(32|64)_BIT", text)
    instructions = re.findall(r"^[ \t]+([a-z]\w*)\s*[^\n]*?//\s*[A-F0-9]+:[ \t]+([A-F0-9 ]+)$", text, re.M)
    ops = Counter(op for op, _ in instructions)
    if not instructions:
        raise ValueError(f"no decoded machine instructions in {isa_path}")
    machine_words = b"".join(bytes.fromhex(words) for _, words in instructions)
    family = lambda prefix: sum(count for op, count in ops.items() if op.startswith(prefix))
    return {
        "target": stats["DEVICE"],
        "wave": wave[1] if wave else "unknown",
        "isa_bytes": stats["ISA_SIZE"],
        "vgpr": stats["USED_VGPRs"],
        "sgpr": stats["USED_SGPRs"],
        "scratch_bytes": stats["SCRATCH_MEM"],
        "lds_bytes": stats["USED_LDS_BYTES"],
        "static_scratch_ops": family("scratch_"),
        "static_readfirstlane_ops": family("v_readfirstlane_"),
        "machine_sha256": sha256(machine_words).hexdigest(),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pairs", type=Path)
    args = parser.parse_args()
    output = []
    for shader in sorted(args.pairs.iterdir()):
        stage = {".Cs": "comp", ".Ps": "pixel"}.get(shader.suffix)
        if stage is None or not shader.is_dir():
            continue
        for variant in ("base", "changed"):
            output.append({"shader": shader.name, "variant": variant, **read_run(shader / variant, stage)})
    if not output:
        parser.error("no matched shader subdirectories found")
    writer = csv.DictWriter(sys.stdout, fieldnames=list(output[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(output)


if __name__ == "__main__":
    main()
