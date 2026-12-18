#!/usr/bin/env bash
# Build gmbox as a single Windows .exe from Linux (or anywhere with a Rust toolchain).
#
#   ./build-windows.sh                # build for x86_64 Windows
#   GMBOX_WIN_TARGET=aarch64-pc-windows-gnullvm ./build-windows.sh
#   ./build-windows.sh --clean        # force a fresh build
#
# The result is copied to dist/gmbox-<target>.exe.  Everything the app needs
# (the web UI, fonts and a bundled SQLite) is compiled into the binary, so the
# .exe runs on its own with no runtime dependencies to install.
#
# Cross compilation uses cargo-zigbuild + Zig, which supplies the MinGW-w64
# C runtime and headers needed to compile the bundled SQLite.  No MSVC, no
# Docker, no administrator rights.
set -euo pipefail

cd "$(dirname "$0")"

TARGET="${GMBOX_WIN_TARGET:-x86_64-pc-windows-gnu}"
ZIG_VERSION="${ZIG_VERSION:-0.13.0}"
TOOLCHAIN_DIR=".toolchain"
ZIG_DIR="$TOOLCHAIN_DIR/zig"
ZIG_URL="https://ziglang.org/download/$ZIG_VERSION/zig-linux-x86_64-$ZIG_VERSION.tar.xz"

say() { printf '\n==> %s\n' "$*"; }

# ---------------------------------------------------------------- rust env
if [ -f "$TOOLCHAIN_DIR/env.sh" ]; then
  # shellcheck disable=SC1091
  . "$TOOLCHAIN_DIR/env.sh"
fi
command -v cargo >/dev/null 2>&1 || { echo "error: cargo not found on PATH" >&2; exit 1; }

# ---------------------------------------------------------------- zig
install_zig() {
  say "Installing Zig $ZIG_VERSION (cross C toolchain)"
  mkdir -p "$TOOLCHAIN_DIR"
  local tarball="$TOOLCHAIN_DIR/zig-$ZIG_VERSION.tar.xz"
  if [ ! -f "$tarball" ]; then
    command -v curl >/dev/null 2>&1 || { echo "error: curl is required to download Zig" >&2; exit 1; }
    curl -L --retry 3 -o "$tarball" "$ZIG_URL"
  fi
  # tar's xz helper is missing on some minimal systems; fall back to python.
  if command -v xz >/dev/null 2>&1; then
    tar xf "$tarball" -C "$TOOLCHAIN_DIR"
  else
    python3 - "$tarball" "$TOOLCHAIN_DIR" <<'PY'
import lzma, sys, pathlib
src, dst = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
out = dst / (src.name + ".tar")
with lzma.open(src, "rb") as f, out.open("wb") as o:
    o.write(f.read())
print("decompressed", out)
PY
    tar xf "$tarball.tar" -C "$TOOLCHAIN_DIR"
    rm -f "$tarball.tar"
  fi
  rm -f "$tarball"
  rm -rf "$ZIG_DIR"
  mv "$TOOLCHAIN_DIR/zig-linux-x86_64-$ZIG_VERSION" "$ZIG_DIR"
}

if [ ! -x "$ZIG_DIR/zig" ]; then
  if command -v zig >/dev/null 2>&1; then
    say "Using zig from PATH ($(zig version))"
  else
    install_zig
  fi
else
  say "Using $("$ZIG_DIR/zig" version)"
fi
export PATH="$PWD/$ZIG_DIR:$PATH"

# ---------------------------------------------------------------- rust target
if ! rustup target list --installed 2>/dev/null | grep -qx "$TARGET"; then
  say "Adding Rust target $TARGET"
  rustup target add "$TARGET"
fi

# ---------------------------------------------------------------- cargo-zigbuild
if ! command -v cargo-zigbuild >/dev/null 2>&1; then
  say "Installing cargo-zigbuild"
  cargo install cargo-zigbuild --locked
fi

# ---------------------------------------------------------------- build
say "Building $TARGET"
if [ "${1:-}" = "--clean" ]; then
  # remove only this target's artifacts (cargo clean --target --release can
  # also wipe the host target/release directory)
  rm -rf "target/$TARGET/release"
fi
cargo zigbuild --release --target "$TARGET"

EXE="target/$TARGET/release/gmbox.exe"
[ -f "$EXE" ] || { echo "error: build did not produce $EXE" >&2; exit 1; }

# Zig links Windows binaries as GUI applications, which leaves no console for
# the startup prompt.  Flip the PE Subsystem field to console (2); it is a
# documented two-byte field and Windows honours it when the file is launched.
say "Marking the executable as a console application"
python3 - "$EXE" <<'PY'
import struct, sys
path = sys.argv[1]
with open(path, "rb") as f:
    d = bytearray(f.read())
pe = struct.unpack_from("<I", d, 0x3C)[0]
assert d[pe:pe + 4] == b"PE\0\0", "not a PE file"
off = pe + 24 + 68                      # optional header: Subsystem
current = struct.unpack_from("<H", d, off)[0]
if current == 3:
    struct.pack_into("<H", d, off, 2)   # 2 = console, 3 = GUI
    with open(path, "wb") as f:
        f.write(d)
    print("    PE subsystem 3 (GUI) -> 2 (console)")
elif current == 2:
    print("    already a console application")
else:
    print(f"    unexpected subsystem {current}, leaving as is")
PY

mkdir -p dist
ARCH="${TARGET%%-*}"
OUT="dist/gmbox-${ARCH}.exe"
cp "$EXE" "$OUT"

say "Done"
printf '  %s  (%s)\n' "$OUT" "$(du -h "$OUT" | cut -f1)"
printf '  Copy it to a Windows PC, put your .mbox next to it and run it.\n'
