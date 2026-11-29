# Coverage

[![Coverage](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Fcoverage.json)](https://bernardopg.github.io/wingdrive/)
[![Rust](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Frust.json)](https://bernardopg.github.io/wingdrive/)
[![Frontend](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Ffrontend-coverage.json)](https://bernardopg.github.io/wingdrive/)

Line coverage of the tests WingDrive runs in CI. The [Coverage workflow](https://github.com/bernardopg/wingdrive/actions/workflows/coverage.yml)
measures `main` every night (05:41 UTC) when commits landed since the last report, and on manual
dispatch. The numbers on this page always show the latest complete run, and nobody edits them by
hand.

**[Open the full report](https://bernardopg.github.io/wingdrive/)** for every file, filterable and sortable.

## By component

| Component | Coverage | What it covers |
|---|---|---|
| Core | ![core](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Fcomponent-core.json) | Daemon, operations, indexing, sync (`core/`) |
| Desktop | ![desktop](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Fcomponent-desktop.json) | Tauri shell, IPC, terminal, launch handling and its crates (`apps/tauri/`) |
| CLI | ![cli](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Fcomponent-cli.json) | `wing` (`apps/cli/`) |
| Server | ![server](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Fcomponent-server.json) | `wing-server` (`apps/server/`) |
| Shared crates | ![crates](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Fcomponent-crates.json) | Crypto, archive, file watcher, branding and the rest of `crates/` |
| Mobile app | ![mobile](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Fcomponent-mobile.json) | React Native application and embedded core (`apps/mobile/`) |
| Interface | ![interface](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Fcomponent-interface.json) | React UI shared by desktop, web and mobile (`packages/interface/`) |
| TypeScript client | ![ts-client](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Fcomponent-ts-client.json) | Generated types, hooks and transport (`packages/ts-client/`) |
| Other packages | ![packages](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Fcomponent-packages.json) | Primitives, AI and assets (`packages/`) |

"no tests" means no test touches that component yet.

## How it is measured

- **Rust:** [`cargo-llvm-cov`](https://github.com/taiki-e/cargo-llvm-cov) runs
  `scripts/coverage-rust.sh`. It covers the tests from `scripts/ci-rust.sh tests`, the unit and
  integration tests of the server and shared crates, and the Linux GTK clipboard test. Install
  `Xvfb` before collecting Linux coverage. The clipboard test starts its own X display.
  Doctests are outside the reported scope.
- **Frontend:** `scripts/coverage-frontend.sh` runs every `bun test` file from the CI workflow with
  `--coverage`, one process per file, and includes the mobile workflow’s `bun test ./src` suite.
  The mobile suite measures JavaScript and TypeScript executed by Bun. Android device and JNI execution are outside that measurement.
- **Report:** `scripts/coverage-report.py` merges the lcov files. A line counts as covered when any
  test ran it. Test files, benchmarks, generated code and dependencies are left out. It writes the
  badges (branch [`badges`](https://github.com/bernardopg/wingdrive/tree/badges)), the HTML report
  (GitHub Pages) and the table on each workflow run page.

The percentages count production lines only:

- **Rust test code is left out.** Items behind `#[cfg(test)]` or `#[cfg(all(test, ...))]`
  (inline `mod tests` blocks, test helpers) and the files of out-of-line test modules
  (`#[cfg(test)] mod tests;`, `#[path = "..."]` matrices) do not count. Before 2026-11-29 they
  counted as covered production lines, which raised the Rust numbers by about 5 points.
- **Untested TypeScript files count as uncovered.** Bun reports only the files a test imports.
  The report adds every tracked `.ts` and `.tsx` source under `packages/` and `apps/mobile/src/`
  that no test imported, with its executable lines estimated from the source (blank lines,
  comments, type-only imports, interfaces, type aliases and lines of closing brackets left out).
  On the files Bun does report, the estimate is within 10% of Bun's count for most files and
  within 1% in total. Before 2026-11-29 these files were missing, so the frontend numbers only
  described the files that already had tests.
- **Left out entirely:** tests (`.test.`, `.spec.`, `_test.rs`, `tests/`, `__tests__/`,
  `__fixtures__/`, `__mocks__/`), stories, generated code, committed build output (`dist/`),
  benchmarks, examples and dependencies. Rust code that no test binary compiles (other
  platforms, features the coverage build leaves off) does not appear either.

The summary table lists, per component, how many files have no covered line at all.

`scripts/coverage-ratchet.py` gates the published numbers against `scripts/coverage-floors.json`
and checks that at least 80% of the production lines changed since the previous report are
covered. It reads the `merged.lcov` the report writes, so both use the same scope. The floors were
re-baselined on 2026-11-29 for the rules above, 0.5 points under the measured values because a
few timing-dependent lines change between runs; raise them by hand as coverage grows. A run that
falls below a floor still publishes its numbers, so the badges always show the latest
measurement, and its "Coverage floors" job fails.

The [COV-00 plan](.tasks/testing/README.md) defines progressive targets for the core, desktop,
CLI and shared interface, with tasks, dependencies and evidence requirements.

For any coverage change, follow the [WingDrive test coverage skill](.agents/skills/wingdrive-test-coverage/SKILL.md).
Record diagnostics and fixes in the owning task, the bug log and Headroom when you confirm a defect.

## Run it locally

```bash
cargo install cargo-llvm-cov && rustup component add llvm-tools-preview
bun install --frozen-lockfile
scripts/coverage-rust.sh coverage/rust/rust.lcov
scripts/coverage-frontend.sh coverage/frontend
python3 scripts/coverage-report.py coverage/site coverage/rust/rust.lcov $(find coverage/frontend -name lcov.info)
xdg-open coverage/site/index.html
```

The instrumented Rust build goes to `target/llvm-cov-target`, apart from the normal `target/`.
