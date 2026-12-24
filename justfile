# WingDrive development commands

# Local secrets (WingDrive's Google client and API key). Git ignores .env.local.
set dotenv-load
set dotenv-filename := ".env.local"

setup:
	bun install
	cargo xtask setup

dev-daemon *ARGS:
	cargo run --features ffmpeg,heif --bin wing-daemon {{ARGS}}

[unix]
dev-desktop *ARGS:
	./scripts/dev-isolated.sh {{ARGS}}

[windows]
dev-desktop *ARGS:
	powershell -NoProfile -ExecutionPolicy Bypass -File scripts/dev-isolated.ps1 {{ARGS}}

dev-mobile:
	cd apps/mobile && bun run start

dev-mobile-ios:
	cd apps/mobile && bun run ios

dev-mobile-android:
	cd apps/mobile && bun run android

build-mobile:
	cargo xtask build-mobile

# Boot the Android emulator used for mobile development (docs/core/mobile-development.mdx).
mobile-emulator avd="wingdrive-api36":
	"$ANDROID_HOME/emulator/emulator" -avd {{avd}} -no-snapshot-save -no-boot-anim

# Build and install the Android debug dev client. Only needed after Rust, Kotlin or native
# dependency changes; JS changes reload through `just dev-mobile`. abi: x86_64 (emulator) or arm64-v8a.
mobile-install-android abi="x86_64":
	cd apps/mobile/android && ANDROID_NDK_HOME="$ANDROID_HOME/ndk/27.1.12297006" WING_ANDROID_ABIS={{abi}} WING_ANDROID_PROFILE=mobile-dev ./gradlew installDebug -PreactNativeArchitectures={{abi}}

# Build the embedded core for the arm64 iOS Simulator on Linux, with x86Sim's SDK
# (docs/core/mobile-development.mdx, "iOS Simulator on Linux"). On macOS: `cargo xtask build-mobile`.
mobile-ios-sim-core *args:
	scripts/mobile-ios-sim-core.sh {{args}}

# Build an unsigned .ipa for a physical iPhone on Linux, into target/ios-ipa/
# (docs/core/mobile-development.mdx, "Unsigned build for a device on Linux"). --no-core skips Rust.
mobile-ios-ipa *args:
	scripts/mobile-ios-ipa.sh {{args}}

# Build the standard test corpus (docs/core/test-corpus.mdx). profile: small, standard or large.
test-corpus profile="standard":
	python3 scripts/test-corpus/corpus.py build test-corpus/WingDriveCorpus --profile {{profile}}

# Build the corpus if it is missing and copy it to /sdcard/WingDriveCorpus on the connected device.
test-corpus-android profile="standard":
	test -f test-corpus/WingDriveCorpus/MANIFEST.json || just test-corpus {{profile}}
	python3 scripts/test-corpus/corpus.py push-android test-corpus/WingDriveCorpus

# Same features as dev-daemon and Tauri dev, so all three reuse one wing-core build.
dev-server *ARGS:
	cargo run --features ffmpeg,heif --bin wing-server {{ARGS}}

test:
	cargo test --workspace

build:
	cargo build --features ffmpeg,heif

build-release:
	cargo build --release

check:
	cargo fmt --check
	cargo clippy --workspace
	./scripts/check-wingdrive-independence.sh
	bun scripts/doc-images/brand.mjs check

fmt:
	cargo fmt

# Drops incremental caches and build artifacts untouched for 7 days; target/ grows past 250 GB otherwise.
clean-stale:
	rm -rf target/debug/incremental target/*/debug/incremental
	cargo sweep --time 7 || echo "cargo-sweep missing: cargo install cargo-sweep"

# Same gates as CI, run against the local warm target/ before every push.
# Rust steps are skipped when no Rust-relevant file changed against origin/main.
# Sample server for documentation screenshots, then `just doc-images` in another terminal.
doc-images-server:
	scripts/doc-images/demo-server.sh

# Retakes the documentation screenshots, all or the ones named, in the WingDrive frame.
doc-images *ARGS:
	bun scripts/doc-images/capture.mjs {{ARGS}}

# Task board: kanban UI for .tasks/ on http://127.0.0.1:7357 (tools/board/README.md).
board *ARGS: _board-deps
	bun tools/board/src/cli.ts serve {{ARGS}}

# Rebuilds the progress tables in the sprint files and ROADMAP.md from the task front matter.
board-sync: _board-deps
	bun tools/board/src/cli.ts sync

# Broken references, invalid fields and stale tables in .tasks/.
board-check: _board-deps
	bun tools/board/src/cli.ts check

_board-deps:
	@[ -d tools/board/node_modules ] || bun install --cwd tools/board --frozen-lockfile

ci-local *ARGS:
	./scripts/ci-local.sh {{ARGS}}

# Type checks the desktop frontend and the interface package it imports.
typecheck:
	bun run typecheck

cli *ARGS:
	cargo run --features ffmpeg,heif --bin wing {{ARGS}}
