"""Compare release and Python CLIs on disposable copies of two camera samples."""
import argparse
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "target" / "release" / ("canon-rename.exe" if os.name == "nt" else "canon-rename")
COMMANDS = {
    "python": [sys.executable, ROOT / "rename_and_move_files.py"],
    "rust": [BIN],
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cr3", type=Path)
    parser.add_argument("jpeg", type=Path)
    parser.add_argument("--pairs", type=int, default=100)
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    if min(args.runs, args.pairs) < 1:
        parser.error("runs and pairs must be positive")

    for preview in (True, False):
        times = {key: [] for key in COMMANDS}
        for i in range(args.runs):
            reference = None
            with tempfile.TemporaryDirectory() as tmp:
                folder = Path(tmp)
                for key in list(COMMANDS)[::(-1 if i % 2 else 1)]:
                    src = folder / "in"
                    dst = folder / "out"
                    src.mkdir()
                    for n in range(args.pairs):
                        for sample, ext in [(args.cr3, "CR3"), (args.jpeg, "JPG")]:
                            shutil.copy2(sample, src / f"IMG_{n:05}.{ext}")
                    cmd = [*COMMANDS[key], "-o", dst, src]
                    if preview:
                        cmd.append("-d")
                    start = time.perf_counter()
                    result = subprocess.run(cmd, capture_output=True)
                    times[key].append(time.perf_counter() - start)
                    if result.returncode:
                        raise RuntimeError(result.stderr.decode(errors="replace"))
                    if preview:
                        actual = result.stdout.splitlines()
                        if dst.exists():
                            raise RuntimeError("Dry run created output")
                    else:
                        actual = sorted(p.relative_to(dst) for p in dst.rglob("*") if p.is_file())
                        if any(src.iterdir()):
                            raise RuntimeError("Input files remain")
                        shutil.rmtree(dst)
                    if len(actual) != 2 * args.pairs or (reference is not None and actual != reference):
                        raise RuntimeError("Different or incomplete results")
                    reference = actual
                    shutil.rmtree(src)
        print("preview" if preview else "move",
              {k: round(statistics.median(v) * 1000, 3) for k, v in times.items()}, "ms")


if __name__ == "__main__":
    main()
