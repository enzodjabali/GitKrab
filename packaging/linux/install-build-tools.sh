#!/bin/bash
set -euo pipefail

if [ $# -ne 1 ]; then
  echo "usage: $0 <amd64|arm64>" >&2
  exit 2
fi

architecture=$1
libraries="libfontconfig-dev libfreetype-dev libwayland-dev libxcb1-dev libxkbcommon-x11-dev"
packages="ca-certificates curl dpkg-dev gcc libc6-dev pkg-config python3"
native=$(dpkg --print-architecture)

case "$architecture" in
  "$native")
    packages="$packages $libraries"
    ;;
  arm64)
    dpkg --add-architecture arm64
    packages="$packages gcc-aarch64-linux-gnu libc6-dev-arm64-cross"
    for library in $libraries; do
      packages="$packages $library:arm64"
    done
    ;;
  *)
    echo "packages for $architecture are not built on $native" >&2
    exit 2
    ;;
esac

export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends $packages

if ! command -v cargo >/dev/null; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  export PATH="$HOME/.cargo/bin:$PATH"
  if [ -n "${GITHUB_PATH:-}" ]; then
    echo "$HOME/.cargo/bin" >> "$GITHUB_PATH"
  fi
fi

if [ "$architecture" = arm64 ] && [ "$native" != arm64 ]; then
  rustup target add aarch64-unknown-linux-gnu
  if [ -n "${GITHUB_ENV:-}" ]; then
    {
      echo "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc"
      echo "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS=-L native=/usr/lib/aarch64-linux-gnu"
      echo "PKG_CONFIG_ALLOW_CROSS=1"
      echo "PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu=/usr/lib/aarch64-linux-gnu/pkgconfig:/usr/share/pkgconfig"
    } >> "$GITHUB_ENV"
  fi
fi
