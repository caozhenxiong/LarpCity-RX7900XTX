"""Rebuild new Opt47-ranked pairs using exactly the Opt47 equivalence and ISA gates."""
from pathlib import Path
from runpy import run_path


if __name__ == "__main__":
    audit = Path(__file__).resolve().parents[2] / "opt47/shader/audit.py"
    run_path(str(audit))["main"](generation=55, baseline=47)
