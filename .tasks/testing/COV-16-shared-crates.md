---
id: COV-16
title: "Cover the shared Rust crates"
status: Done
assignee: bernardopg
parent: COV-00
priority: Medium
milestone: M3
sprint: S06
tags: [coverage, testing]
related_tasks: [COV-00, COV-11]
last_updated: 2026-12-03
---

## Description

The coverage report measures the shared crates component and `scripts/coverage-floors.json` keeps a
floor for it, but no COV task set a goal for it. On `main` at `a8cf40e` (Coverage run 46778484523,
2026-12-02) it reads 68.9% (4,842 / 7,032 lines). Goal: 75% of instrumented lines, with the same
rules as the rest of the epic: no exclusions to raise the average, bugs found go to
[BUGS.md](BUGS.md) with a regression test.

Scope: `crates/`. The desktop crates under `apps/tauri/` belong to COV-07.

## Implementation Steps

- [x] List the files with the most uncovered lines in the component from the latest Coverage run.
- [x] Add tests for behavior, failure paths and edge cases, in the runner that CI and the coverage
      collector already use.
- [x] Record every defect the tests find in [BUGS.md](BUGS.md), fix it and keep the test that
      reproduces it.
- [x] Raise the floor in `scripts/coverage-floors.json` to 0.5 points under the new measurement.

## Acceptance Criteria

- [x] The component reaches 75% of instrumented lines in a full Coverage run on `main`.
- [x] The measured denominator does not shrink, except for files that stop being production code.
- [x] Each defect found has a regression test that fails without its fix.

## 2026-12-03

Baseline (Coverage run 46778484523, `a8cf40e`, filtered with `scripts/coverage-report.py`'s
rules): 4,842 / 7,032 lines (68.9%). The largest gaps were whole crates with no tests at all:
`wing-media-metadata` (28 / 470), `wing-actors` (0 / 124), `wing-client` (18 / 144),
`wing-utils` (12 / 44), and parts of `wing-crypto` (230 / 410) and `wing-images` (72 / 229).
`wing-archive` (engine, script adapter, db) and `wing-task-system` (worker runner) have the next
largest gaps and were left for later. The SDK crates are not in `scripts/coverage-rust.sh`'s list,
so they are not measured.

New integration tests, in the `--tests` targets `scripts/coverage-rust.sh` already runs:

- `crates/media-metadata/tests/exif.rs`: EXIF parsing of TIFF blobs written with the `exif`
  crate's writer: camera fields, numeric fields, resolution fallbacks, flash bits, dates and their
  serde form, GPS coordinates, altitude and direction, plus codes, orientation (thumbnail
  rotation), composite and color profile, files without EXIF, unknown formats and missing files.
- `crates/actors/tests/actors.rs`: start, stop, restart, panicking actors, a stop request left over
  from a previous run, and an actor that ignores stop (paused Tokio clock, so the one-minute abort
  takes no time). `wing-actors` gained a Tokio dev-dependency for this.
- `crates/wing-client/tests/client.rs`: queries and actions against a mock daemon on a loopback
  socket, every reply format, daemon errors, malformed and empty replies, media listing, thumbnail
  URLs and thumbnail selection.
- `crates/crypto/tests/primitives.rs`: key conversions and sizes, one-shot encryption round trip
  and tampering, the seeded RNG and its old `rand_core` interface, `Protected`, constant-time
  helpers, and each failing step of `erase`/`erase_sync` through a stream that fails on demand.
- `crates/images/tests/images.rs`: SVG rendering size, broken SVG/PNG, unsupported and missing
  files, the size limit (sparse file), PDF with or without pdfium, conversion, extension parsing.
- `crates/utils/tests/error.rs`: `FileIOError`, `NonUtf8PathError` and `report_error`.

Measurement: `cargo llvm-cov --no-report --locked -p wing-media-metadata -p wing-actors -p
wing-utils -p wing-crypto -p wing-images -p wing-client --lib --tests` (in one run with
`wing-server`), then `cargo llvm-cov report --lcov`, filtered with the report's rules. Per crate,
before and after:

| Crate | Before | After |
| --- | --- | --- |
| `wing-media-metadata` | 28 / 470 (6.0%) | 503 / 511 (98.4%) |
| `wing-actors` | 0 / 124 (0.0%) | 117 / 126 (92.9%) |
| `wing-client` | 18 / 144 (12.5%) | 149 / 149 (100%) |
| `wing-utils` | 12 / 44 (27.3%) | 44 / 44 (100%) |
| `wing-crypto` | 230 / 410 (56.1%) | 378 / 410 (92.2%) |
| `wing-images` | 72 / 229 (31.4%) | 196 / 226 (86.7%) |

The other crates are unchanged, so the component should read about 5,869 / 7,077 lines (82.9%)
in a full run. The `wing-media-metadata` denominator grew with the fixes below (the flash code
table and the GPS helpers).

Defects found and fixed (each in [BUGS.md](BUGS.md) with its regression test): the flash bits
were decoded from the enum position instead of the EXIF value, and "return not detected" was read
from a reserved value; bit depth, contrast, saturation and sharpness were always empty; the date
taken was the file's last change date; GPS altitude and direction were lost when not whole numbers
and altitude below sea level was positive; plus codes with several `+` were accepted; a restarted
actor stopped at once on an old stop request; stopping an actor that ignores stop panicked;
`wing-client` lost the text of structured daemon errors; image conversion decoded the file with
the target format's handler.

Open: `wing-archive` and `wing-task-system` gaps, the floor in `scripts/coverage-floors.json`
(the coordinator raises it) and the full-run criterion.

## Full Coverage run 2026-12-03

Coverage run 47088594187 (`main` at `2dcd3aab9`, 2026-12-03): Shared crates goes from 68.9% (4,842 / 7,032) to 82.8% (5,857 / 7,075). The denominator grew, so no line left the
measurement. The nine defects found are in BUGS.md, each with a regression test that failed without its fix (PR #664). The floor in `scripts/coverage-floors.json` is now 0.5 points under the
measured value.
