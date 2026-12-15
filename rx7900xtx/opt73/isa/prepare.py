"""Build an isolated translator and replay the private Opt70 guest catalog."""
from pathlib import Path
import os
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
PRIVATE = ROOT / "rx7900xtx/local/opt73/isa"
SOURCE = ROOT.parent / "LarpCity-RX7900XTX-Opt70/cache/pipelines/created-shaders.bin"
KEY = "919bafe017d59512"


def change(path, before, after):
    text = path.read_text(encoding="utf8")
    if text.count(before) != 1:
        raise RuntimeError(f"source drift in {path.name}")
    path.write_text(text.replace(before, after), encoding="utf8")


def prepare(work):
    work.mkdir(exist_ok=False, parents=True)
    for name in ["larp-shader", "larp-tracy"]:
        sub = Path("crates") / name
        shutil.copytree(ROOT / sub, work / sub)
    for name in ["Cargo.toml", "Cargo.lock"]:
        shutil.copy2(ROOT / name, work / name)
    change(work / "Cargo.toml", 'members = ["crates/*", "apps/*"]', 'members = ["crates/*"]')
    src = work / "crates/larp-shader/src"
    emit = src / "emit"
    change(emit / "bitcode/opt.rs", "pub(crate) mod opt14;",
           'pub(crate) mod opt14;\n#[cfg(test)]\n#[path = "opt72.rs"]\npub(crate) mod opt72;')
    change(src / "lib.rs", 'include_str!("emit/bitcode/opt14.rs"),',
           'include_str!("emit/bitcode/opt14.rs"),\n        include_str!("emit/bitcode/opt72.rs"),')
    place = "super::bitcode::opt_profile::finish(&mut self.m, passes);"
    change(emit / "shader.rs", place, place + """
            #[cfg(test)]
            super::bitcode::opt::opt72::finish(&mut self.m, passes);""")
    shutil.copy2(HERE / "opt72.rs", emit / "bitcode/opt72.rs")


def export(work):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("LARP_", "RX_"))}
    env.update(CARGO_TARGET_DIR=str(PRIVATE / "target"), RX_OUTPUT=str(work), RX_CATALOG=str(SOURCE),
               TEMP=str(work), TMP=str(work))
    with (work / "build.log").open("xb") as log:
        subprocess.run(["cargo", "test", "--manifest-path", work / "Cargo.toml", "--offline",
                        "-p", "larp-shader", "--lib", "opt72", "--", "--include-ignored",
                        "--nocapture", "--test-threads=1"], env=env, cwd=work, stdout=log,
                       stderr=subprocess.STDOUT, check=True)


if __name__ == "__main__":
    if len(sys.argv) != 2 or not re.fullmatch(r"[A-Za-z0-9_-]+", sys.argv[1]):
        sys.exit("Give one fresh private output name")
    folder = PRIVATE / sys.argv[1]
    prepare(folder)
    export(folder)
