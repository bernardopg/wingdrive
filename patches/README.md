# Local crate patches

## proc-macro-error2-2.0.1

`wasmer-derive` (Wasmer 7.1, pinned in `core/Cargo.toml`; 7.5 still uses it)
depends on `proc-macro-error2` 2.0.1, the last release, unmaintained since
2024-09. Its `__export` module re-exports the private `extern crate
proc_macro`, which rustc flags as E0365 ("will be rejected by a future version
of Rust", rust-lang/rust#127909) on every build. This is 2.0.1 with the
compiler's suggested one-line fix (`extern crate proc_macro;` ->
`pub extern crate proc_macro;` in `src/lib.rs`). Remove once a
`proc-macro-error2` release fixes it
(GnomedDev/proc-macro-error-2#13) or Wasmer drops the dependency.

## CORE-024 timestamp dependencies

The library sources below come from the registry archives. The local manifests omit
test and example targets and their development dependencies. Each directory
contains the upstream MIT license. Retire each patch when the corresponding
upstream release stops enabling chrono implicitly.

- [sea-orm-migration 2.0.4](https://github.com/SeaQL/sea-orm/tree/db40a19a7bde7be8e1c4b346b1b70d72e87f0245/sea-orm-migration)
  enables sea-orm defaults unconditionally. The patch selects the same features
  except with-chrono, preserving schema sync, streaming and SQLite RETURNING.
- [specta-swift 0.0.7](https://github.com/specta-rs/specta/tree/f88ad11c78748e47dd1c66289139f84e8964702a/specta-swift)
  enables chrono04 on Specta. The exporter uses the string representation
  supplied by WingDrive for UTC instants and needs only derive and uuid1.
  In src/swift.rs, convert_enum_case maps hyphens to underscores before
  converting the Swift identifier. This preserves the wire value. Verify
  that NetworkTransport emits `case localOnly = "local-only"` when updating.

Check both edges with `cargo tree --workspace --locked -i chrono` on Linux.
Check platform-specific dependencies separately with `--target all`.

## Windows dependencies in CORE-024

- [netwatch 0.20.3](https://github.com/n0-computer/net-tools/tree/900a2e64d244f21bbf0dfd610506d511fae5a45a/netwatch)
  reads route properties through WMI. It uses no date fields. Omit its
  unused chrono dependency and disable the default chrono feature of wmi.
- [rars 0.13.4](https://github.com/bitplane/rars/tree/33b2cd8c3409254cd4560ab41be0053d6ce4f8da/crates/rars)
  uses Jiff for the Windows offset at a Unix instant in `src/local_zone.rs`.
  Keep the archive format, ambiguous-time lookup and Unix TZif logic unchanged.

These libraries come from the registry with their published licenses.
Their manifests omit examples and development targets. Update the sources
and reapply the Windows changes when upgrading. Remove the patches when
upstream releases no longer require chrono on Windows.
