#!/usr/bin/env bash
#
# Build distributable artifacts for the Rust build of Squeeze.
#
#   ./dist.sh macos     → dist/Squeeze-<version>-rust-macos-<arch>.zip  (Squeeze.app)
#   ./dist.sh deb       → dist/Squeeze-<version>-rust-<arch>.deb        (Linux, cargo-deb)
#   ./dist.sh windows   → dist/Squeeze-<version>-rust-windows-x86_64.zip (.exe)
#   ./dist.sh all       → everything this machine can build
#
# Nothing here is required for development: `cargo run --release` is enough.
# The .deb and .exe are normally built by .github/workflows/rust-release.yml,
# which runs each target on its own OS with native toolchains.

set -euo pipefail
cd "$(dirname "$0")"

VERSION="${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}"
DIST="$(cd .. && pwd)/dist"
mkdir -p "$DIST"

log() { printf '\033[1m→\033[0m %s\n' "$*"; }
fail() {
    printf '\033[31merror:\033[0m %s\n' "$*" >&2
    exit 1
}

sign_macos() {
    # Ad-hoc signature so the app can launch locally. Distribution builds need
    # a Developer ID and notarization (see TODO.md).
    if command -v codesign >/dev/null 2>&1; then
        codesign --force --deep --sign - "$1" >/dev/null 2>&1 || true
    fi
}

build_macos() {
    [ "$(uname -s)" = "Darwin" ] || fail "macOS bundles must be built on macOS (use the CI workflow for cross-OS releases)."

    log "Building release binary (macOS)"
    cargo build --release

    local arch app out
    arch="$(uname -m)"
    app="target/release/Squeeze.app"
    rm -rf "$app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
    cp target/release/squeeze "$app/Contents/MacOS/squeeze"
    cp packaging/Info.plist "$app/Contents/Info.plist"
    sed -i.bak "s/__VERSION__/${VERSION}/g" "$app/Contents/Info.plist"
    rm -f "$app/Contents/Info.plist.bak"
    cp ../Assets/AppIcon.icns "$app/Contents/Resources/AppIcon.icns"
    sign_macos "$app"

    out="$DIST/Squeeze-${VERSION}-rust-macos-${arch}.zip"
    rm -f "$out"
    ditto -c -k --sequesterRsrc --keepParent "$app" "$out"
    log "wrote $out"
}

build_deb() {
    [ "$(uname -s)" = "Linux" ] || fail ".deb packages must be built on Linux (or in CI). The bundled binary must be an ELF from this distro."
    command -v cargo-deb >/dev/null 2>&1 || fail "cargo-deb is missing. Install it with: cargo install cargo-deb --locked"

    command -v dpkg-deb >/dev/null 2>&1 || fail "dpkg-deb is missing. Install dpkg (Debian/Ubuntu) first."

    log "Building .deb"
    cargo deb --deb-version "$VERSION"

    local arch deb out
    arch="$(dpkg --print-architecture)"
    deb="$(find target/debian -maxdepth 1 -name '*.deb' -print -quit)"
    [ -n "$deb" ] || fail "cargo-deb did not produce a .deb in target/debian"
    out="$DIST/Squeeze-${VERSION}-rust-${arch}.deb"
    cp "$deb" "$out"
    log "wrote $out"
}

build_windows() {
    log "Building Windows .exe"

    if [ "$(uname -s)" = "Darwin" ] || [ "$(uname -s)" = "Linux" ]; then
        # Cross-compile from another OS if the tooling is present; otherwise
        # point at CI, which builds on windows-latest.
        command -v cargo-zigbuild >/dev/null 2>&1 || fail "cross-compiling to Windows needs cargo-zigbuild: cargo install cargo-zigbuild && rustup target add x86_64-pc-windows-gnu"
        cargo zigbuild --release --target x86_64-pc-windows-gnu
        local exe="target/x86_64-pc-windows-gnu/release/squeeze.exe"
    else
        cargo build --release
        local exe="target/release/squeeze.exe"
    fi

    [ -f "$exe" ] || fail "expected Windows binary at $exe"

    local out
    out="$DIST/Squeeze-${VERSION}-rust-windows-x86_64.zip"
    rm -f "$out"
    if command -v zip >/dev/null 2>&1; then
        zip -j -q "$out" "$exe"
    elif command -v powershell.exe >/dev/null 2>&1; then
        powershell.exe -NoProfile -Command \
            "Compress-Archive -Force -Path '$(cygpath -w "$exe" 2>/dev/null || echo "$exe")' -DestinationPath '$(cygpath -w "$out" 2>/dev/null || echo "$out")'"
    else
        fail "need zip (or PowerShell) to package the .exe"
    fi
    log "wrote $out"
}

case "${1:-all}" in
    macos) build_macos ;;
    deb) build_deb ;;
    windows | exe) build_windows ;;
    all)
        build_macos || true
        build_deb || true
        build_windows || true
        ;;
    *)
        fail "unknown target '$1' (use: macos, deb, windows, all)"
        ;;
esac
