# Photo Organizer in Rust

This branch keeps the Python CLI as a reference. Build with Rust 1.88+ and
install ExifTool for files without a native capture date (see below).

```sh
cargo build --release --locked
# Preview first. Omit -d to actually move photos.
./target/release/canon-rename -d /path/to/photos
./target/release/canon-rename -d --exiftool-only /path/to/photos
./target/release/canon-rename -w 8 -o /path/to/output /path/to/photos
cargo test --release --locked
```

Use `-c` or `--copy` to keep the source photos. Without this flag the default
is to move them. A second copy into the same output creates numbered duplicates
(`_2`, `_3`, …). Add `-d` to preview without writing anything to the destination.

```sh
./target/release/canon-rename -c -d -o /path/to/output /path/to/photos
./target/release/canon-rename --copy -o /path/to/output /path/to/photos
```

On Windows use `target\release\canon-rename.exe`. The same short options and
folder layout as the Python CLI apply. In Rust, `-w` also limits metadata
parallelism, and `-v` prints individual moves. The summary reports native hits.

The fast path reads up to 16 KiB per file, looking for DateTimeOriginal in
Canon CR3 (moov / Canon UUID / CMT2), JPEG APP1 or TIFF-based ARW, NEF and DNG.
Unrecognized layouts, missing tags and invalid dates go to batched ExifTool
along with ORF, RAF and RW2. Only files inspected without a usable date use
local modification time. A failed ExifTool batch aborts before any moves.
Use `--exiftool-only` for comparison, especially with edited or conflicting
metadata. The native reader does not reconcile XMP or validate image payloads.

Use UTF-8 filenames and trusted, stable source and destination directories.
Copies and cross-volume moves write to a temporary file in the destination directory,
preserve file permissions and timestamps, sync and publish without replacing
existing files. Only moves remove the source. Extended attributes and ACLs are
not explicitly copied. Ctrl+C stops new moves and allows in-flight moves
to finish. A running ExifTool batch may delay shutdown.

## Reproduce the benchmark

```sh
python scripts/benchmark.py sample.CR3 sample.JPG --pairs 500 --runs 5
```

The script makes disposable copies in the system temp directory. Allow space
for 500 copies of each file, or reduce `--pairs` for full-sized images.
It times CLI startup through exit, excludes fixture setup, alternates run
order and checks preview lines and final relative paths across implementations.

On Linux with ExifTool 13.25, 500 copies each of the ExifTool test fixtures
[CanonRaw.cr3](https://github.com/exiftool/exiftool/blob/master/t/images/CanonRaw.cr3)
and [Canon.jpg](https://github.com/exiftool/exiftool/blob/master/t/images/Canon.jpg)
gave these medians over five runs with default worker counts.

| 1,000 files | Python | Rust release |
| --- | ---: | ---: |
| Preview | 2,423 ms | 6.6 ms |
| Same-filesystem moves | 2,702 ms | 10.4 ms |

This measures small, freshly copied, cached files with 100% native date hits.
The main saving is skipping ExifTool. It does not predict SD card, network
storage, cold cache or cross-volume throughput.

---

# Photo Organizer (`rename_and_move_files.py`)

Fast batch photo organization by EXIF date.

## Features

- **Speed**: Batched exiftool calls + multithreaded file moves (10-50x faster than sequential)
- **Formats**: CR3, DNG, ARW, NEF, ORF, RAF, RW2, JPG, JPEG
- **Folder structure**: `YYYY_MM_DD/` with `!orig/` and `!jpg/` subfolders
- **Naming**: `YYYY_MM_DD_HHMMSS_original_name.extension`
- **Safety**: dry-run mode, duplicate handling, graceful Ctrl+C

## Requirements

- Python 3.10+
- exiftool

```bash
# Ubuntu/Debian
sudo apt install libimage-exiftool-perl

# macOS
brew install exiftool

# Windows
# Download from https://exiftool.org
```

## Usage

```bash
# Basic — organize current folder
./rename_and_move_files.py

# Specify input folder
./rename_and_move_files.py /path/to/photos

# Different output folder
./rename_and_move_files.py -o /output /path/to/photos

# Dry run — preview changes without moving files
./rename_and_move_files.py -d /path/to/photos

# Move RAW files to !orig (by default only JPEGs go to !orig)
./rename_and_move_files.py -r /path/to/photos

# More workers (faster on NVMe)
./rename_and_move_files.py -w 16 /path/to/photos

# Fewer workers (safer on HDD)
./rename_and_move_files.py -w 1 /path/to/photos

# Verbose — detailed logs
./rename_and_move_files.py -v /path/to/photos
```

## Options

| Option | Description |
|--------|-------------|
| `-o, --output DIR` | Output folder (default: same as input) |
| `-d, --dry-run` | Preview changes without moving files |
| `-r, --raw-subfolder` | Move RAW files to `!orig/` (by default only JPEGs) |
| `-w, --workers N` | Number of parallel workers (default: 12, range: 1-64) |
| `-v, --verbose` | Detailed log output |
| `-V, --version` | Show version and exit |

## Output structure

By default, **JPEGs go to `!orig/`** and **RAW files stay in the date folder root**.
With `-r`, RAW files also go to `!orig/`.

```
/output/
├── 2024_01_15/
│   ├── !jpg/                              # empty, reserved for external JPEG processing tools
│   ├── !orig/
│   │   ├── 2024_01_15_143052_IMG_1234.JPG # JPEGs always go here
│   │   └── 2024_01_15_143052_IMG_1234.CR3 # RAW here only with -r
│   ├── 2024_01_15_143052_IMG_1234.CR3     # RAW here without -r (default)
│   └── 2024_01_15_143105_IMG_1235.CR3
├── 2024_01_16/
│   └── ...
```

## How it works

1. **Scan** — `os.scandir()` finds files with supported extensions
2. **EXIF** — Batched `exiftool` calls read dates for all files at once, split across up to 8 parallel exiftool processes (exiftool itself is single-threaded)
3. **Fallback** — No EXIF data? Uses the file modification date instead. If neither is available, the file is skipped with a warning
4. **Conflicts** — Duplicate filenames get a `_2`, `_3`, etc. suffix
5. **Move** — `ThreadPoolExecutor` moves files in parallel

## Performance

| Storage | Recommended workers | Speedup |
|---------|---------------------|---------|
| NVMe | 8-16 | 5-10x |
| SATA SSD | 4-8 | 3-5x |
| HDD | 1-2 | 1x (sequential is better) |

## Error handling

- **Missing exiftool** — Clear message with installation instructions
- **Permission denied** — Logs error, continues with remaining files
- **Ctrl+C** — Finishes current operations, reports progress
- **No EXIF date** — Falls back to file modification date; skips file only if neither is available
- **exiftool failure** (timeout, killed) — Aborts with exit code 1 before moving anything; dates are unknown, so no mtime fallback
- **Unreadable file** (exiftool could not open it) — Reported as an error and left in place; never filed by mtime
- **Symbolic links** — Skipped (moving a link would break relative targets)
- **Existing destination** — Never overwritten; a name that becomes taken mid-run is reported as an error

## Development

```bash
# Install dev dependencies
pip install -e ".[dev]"

# Run tests
pytest

# Run tests with coverage
pytest --cov
```

## Exit codes

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | Errors (missing exiftool, invalid or unreadable input folder, exiftool failure, failed moves) |
| 2 | Argument error |
| 130 | Interrupted by Ctrl+C |

## License

MIT
