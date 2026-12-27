# Squeeze

<img src="Assets/logo.png" width="128" alt="Squeeze logo">

Fast, local video compression for macOS. Drop in a video, pick a preset, get a dramatically smaller MP4 — no uploads, no accounts, everything stays on your Mac.

A ~3-minute portrait 1080×1920 file compresses from 432 MB to 68 MB in under 30 seconds (≈7× realtime) at visually lossless quality (SSIM 0.988).

## Requirements

- macOS 13 or later on Apple Silicon (the distributed build is arm64-only)
- [ffmpeg](https://ffmpeg.org) installed via Homebrew:
  ```sh
  brew install ffmpeg
  ```

## Install

Download `Squeeze-1.0-macOS-arm64.dmg` from
[Releases](https://github.com/desmondknunoo/squeeze/releases), mount it,
and drag Squeeze to Applications.

> The build is ad-hoc signed, so the first launch needs right-click → Open.

## Use

1. Drop a video anywhere in the window (or choose a file).
2. Pick a **Compression Level**: High Quality, Balanced, Maximum Compression, or Web Optimized. Each preset shows an estimated output size.
3. The output filename is editable and saves beside the original — one click on **Compress & Save** and you're done.
4. While encoding you'll see live progress with time left and encoding speed. When finished, use **Show in Finder** or start another video.

**Simple vs Advanced:** Simple mode (the default) shows only the essentials. Advanced mode adds a 2×2 preset grid, encoder choice (Hardware H.264 / Hardware HEVC / Software x264), resolution options, an output-size estimate sidebar, full file details, and live encoder stats. Switch anytime in Settings (⌘,).

## Settings

- **General** — default interface (Simple/Advanced)
- **Appearance** — System/Light/Dark, plus theme colour (Red default)
- **Behavior** — check ffmpeg on launch, show/hide compression estimates, ask before replacing existing files

## How it works

- Apple Silicon hardware encoding (`h264_videotoolbox` / `hevc_videotoolbox`) with a tuned software x264 fallback.
- AAC audio is passed through bit-identically; other audio is re-encoded once.
- Resolution choices never upscale, and portrait vs landscape is handled correctly.
- HDR (PQ/HLG) sources are tone-mapped to properly tagged BT.709 SDR.
- Accurate progress from ffprobe duration plus ffmpeg's progress pipe; failed or cancelled runs never leave partial files behind.

## Development

```sh
./build.sh   # builds build/Squeeze.app
./dist.sh    # builds versioned DMG + ZIP + checksums in dist/
```

Workflow: all work happens on `develop`; `main` is protected and only receives merges via pull request (`gh pr create --base main --head develop`).

## Rust (macOS, Windows and Linux)

`rust/` is a cross-platform port of the SwiftUI app, built with egui. It keeps the same four presets, ffmpeg argument list, HDR tonemapping, audio passthrough, output-size estimates and cancel guarantees. Hardware encoders are detected from `ffmpeg -encoders` (VideoToolbox on macOS, NVENC/QSV/AMF on Windows and Linux) and fall back to software x264.

```sh
cd rust
cargo run --release     # needs ffmpeg and ffprobe on PATH (or beside the binary)
cargo test              # helper tests + a real ffmpeg round-trip
```

Packaging is wired for all three platforms:

```sh
cd rust
./dist.sh macos         # dist/Squeeze-<version>-rust-macos-<arch>.zip (Squeeze.app)
./dist.sh deb           # Linux only, needs cargo-deb
./dist.sh windows       # Windows, or cargo-zigbuild to cross-compile the .exe
```

`.github/workflows/rust-release.yml` builds the `.app.zip`, `.exe.zip` and `.deb` on native runners for a `v*` tag and attaches them to a GitHub release.

Requirements: Rust 1.95+ and ffmpeg from Homebrew, apt, winget or anywhere on `PATH`. Bundled ffmpeg binaries placed next to the executable are used first.
