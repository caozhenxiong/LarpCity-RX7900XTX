"""Byte-exact check of paired, tightly packed GPU readbacks from one replay case."""
import argparse
import hashlib
import json
import re
from pathlib import Path

DIGEST = re.compile("[0-9a-f]{64}")


def compare(left, right):
    # Reject mismatched resources, input snapshots, bindings and frame state
    # before inspecting output. Every listed subresource must have landed.
    def read(folder):
        m = json.loads((folder / "replay.json").read_text(encoding="utf-8-sig"))
        for field in ("inputs_sha256", "bindings_sha256", "dxil_blake3"):
            if not DIGEST.fullmatch(m.get(field, "")):
                raise ValueError(f"missing {field}")
        if (not re.fullmatch("[0-9a-f]{16}", m.get("shader", "")) or m.get("completed") is not True
                or not isinstance(m.get("outputs"), dict) or not m["outputs"]):
            raise ValueError("unconfirmed execution or missing output list")
        return m

    a, b = read(left), read(right)
    for key in ("shader", "inputs_sha256", "bindings_sha256", "outputs"):
        if a[key] != b[key]:
            raise ValueError(f"mismatched replay {key}")
    result = {}
    for name, desc in a["outputs"].items():
        if (not re.fullmatch(r"[A-Za-z0-9_-]{1,80}\.bin", name) or not isinstance(desc, dict)
                or not desc.get("format") or desc.get("packed") is not True
                or any(type(desc.get(k)) is not int or desc[k] <= 0 for k in ("rows", "row_bytes", "slices"))):
            raise ValueError("expected named, packed subresources")
        size = desc["rows"] * desc["row_bytes"] * desc["slices"]
        digest = hashlib.sha256()
        x, y = left/name, right/name
        if any(p.stat().st_size != size or p.resolve().parent != p.parent.resolve() for p in (x, y)):
            raise ValueError(f"invalid output length or path for {name}")
        with x.open("rb") as first, y.open("rb") as second:
            pos = 0
            while pos < size:
                count = min(size-pos, 1 << 20)
                u, v = first.read(count), second.read(count)
                if len(u) != count or len(v) != count:
                    raise ValueError("incomplete readback")
                if u != v:
                    diff = next(i for i, (l, r) in enumerate(zip(u, v)) if l != r)
                    raise ValueError(f"{name} differs at packed byte {pos+diff}")
                digest.update(u)
                pos += count
        result[name] = digest.hexdigest()
    return dict(shader=a["shader"], baseline=a["dxil_blake3"], candidate=b["dxil_blake3"],
                outputs=result, identical_code=a["dxil_blake3"] == b["dxil_blake3"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    print(json.dumps(compare(args.baseline, args.candidate), indent=2))
