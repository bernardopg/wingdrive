# Dependency review, 2026-12-14

This review starts at 8757d8a9a, after the v3.16.0 tag. The published tag does not include these changes.

## What changed

| Area | Selected versions | How to verify |
| --- | --- | --- |
| Rust | Tauri 2.13.1, Tokio 1.54.2, iroh 1.7, sevenz-rust2 0.28, jsonschema 0.66 | Run `cargo check --locked --workspace --all-targets`. Check the two standalone lockfiles under extensions separately. |
| Web and desktop | Node 26.15.0, React 19.3.1, Vite 8.4.3, Playwright 1.66.0 | Build apps/web and apps/tauri. Run the Bun test commands from ci.yml in separate processes to isolate mocks. |
| Mobile | Expo 58.1.3, Router 58.1.0, ESLint 10.17.0, Prettier 3.10.3 | Run `bunx expo install --check`, `bun run lint` and `bunx expo export --platform android` from apps/mobile. |
| Actions | CodeQL 4.39.7, Gradle Actions 6.5.0, install-action 2.91.1, action-gh-release 3.0.6 | Compare each action commit with the release tag, dereferencing annotated tags. Run `actionlint`. |
| Build tools | NASM 3.02, mold 3.0.0, libclang 23.1.7, VMAF 3.2.1 | Verify archive hashes before extraction. Windows also checks the DLL hash on cache hits. |
| Containers | Ubuntu 26.04 LTS, Bun 1.4.5, Flatpak GNOME 51 | Compare the index digest with `docker buildx imagetools inspect`. Keep both Ubuntu stages on the same digest. |

Rust 1.100.1, Bun 1.4.5, SwiftRs 1.0.9, cargo-ndk 4.1.2 and artifact-signing-cli 0.12.0 were already current at review time.

## Compatibility decisions

- SQLx SQLite 0.9.1 requires libsqlite3-sys below 0.41. Cargo rejected rusqlite 0.44 because it needs 0.41 and both packages link SQLite. Upgrade SQLx first, then change both bindings together and test encrypted libraries.
- Wasmer 7.1.0 stays pinned pending CORE-027. The legacy redb reader and rand_core adapter must still accept the older data and trait versions.
- Expo SDK 58 selects React Native 0.88.2, React 19.3.0, Babel 7 and its native modules. Upgrade Gradle, Kotlin and the NDK with the native template. Keep Lightning CSS 1.30.1 until react-native-css accepts newer parsers.
- tsup generates declarations through the TypeScript 6 JavaScript API in the AI and primitives packages. Mobile also uses TypeScript 6. Desktop and web use 7.0.2.
- Expo spawn-async calls the default export of cross-spawn. Version 8 provides named exports. Keep 7.1.2 until consumers migrate.
- jsdom 31.3 calls an undici decompression interceptor missing from Bun. Nine hook suites failed at setup. They now use the same Happy DOM registration as the client integration tests. Jest keeps its own environment.

## Local evidence on Linux

- Frozen installs passed for the root, tools/board, website and website/raw-assets/promo. Bun audit reported no vulnerabilities in these four dependency trees.
- All 151 individual Bun test commands passed on the repeat run (1,057 tests). The board passed 16 tests and strict validation of 413 tasks. The Python script suite passed 49 tests.
- The web, Tauri frontend, AI, primitives and website builds passed. The site generated 65 pages and the blog checker found five posts in each language.
- Expo dependency checks, lint, type checks and Android JavaScript export passed. The Docker web stage built on Linux. Native packaging and Windows linking require separate CI results.
- All three Cargo audits exited successfully with the repository's existing advisory policy. The workspace reported maintenance warnings for chrono, paste, zbus_names, zvariant and zvariant_derive. Both extensions reported chrono. Wasmer 7.1.0 still pulls memmap2 0.6.2 through shared-buffer 0.1.4 (RUSTSEC-2026-0186). Recheck that path during CORE-027. The separate memmap2 0.9.12 does not replace it.
- PowerShell on Linux extracted libclang from the verified upstream archive using bsdtar and verified the DLL again on the second run. This checks archive layout, checksum and cache reuse. Windows CI must verify the Windows tools and MSVC build.
- The workspace check passed for all targets. Regenerating the TypeScript client produced no diff. The search suite passed 25 tests and skipped its two opt-in cases. The share protocol and task validator run passed 24 tests. After tar 0.4.47 appeared during validation, the archive library passed all 14 tests with that patch. Both extensions resolved with locked metadata.
- The workspace formatting check reported existing differences in CLI coverage tests, the Tauri admin module and its tests, and the Windows elevation helper. This change leaves those Rust files untouched.
