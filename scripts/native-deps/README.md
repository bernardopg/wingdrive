# Native dependencies

`cargo xtask setup` downloads FFmpeg, libheif, PDFium and protoc as prebuilt archives from this
repository's `native-deps-*` releases. `xtask/src/native_deps.rs` maps each archive to its release.

- `native-deps-v0.26` is a mirror of the Spacedrive native-deps release of the same number. It also
  holds the sources of the recipe that built it, `native-deps-recipe-src.tar.xz` (AGPL-3.0).
- `native-deps-v0.26.1` replaces the `x86_64-linux-gnu` and `x86_64-windows-gnu` archives. They are built
  by `.github/workflows/native-deps.yml` from the same recipe with `x86-64-baseline.patch` applied.

## Why there is a patch

The original recipe compiles everything for x86-64-v2, and its VVC encoder (vvenc) for SSE4.1. Both run
at library load, so `wing` and `wing-daemon` died with SIGILL on processors without SSE4.1, such as the
AMD Phenom II (#796). The patch builds for plain x86-64 and leaves vvenc out. Codecs keep their SSE4 and
AVX code, because they choose it at run time. WingDrive never encodes VVC, and FFmpeg still decodes it.

The patch also drops ONNX Runtime and the YOLOv8 model. No WingDrive crate loads them, ONNX Runtime
needs SSE4.1 as well, and its 1.19.2 sources no longer build with the recipe.

## Changing the libraries

1. Edit the patch, or the recipe archive in the workflow, and open a draft pull request. The workflow builds
   the archives, then loads every library WingDrive ships on an emulated Phenom.
2. Publish the run's artifacts, with their source archives, under a new `native-deps-*` tag. Pass
   `--latest=false`, because the updater and the website read the latest release.
3. Point `xtask/src/native_deps.rs` at the new release in the same pull request.
