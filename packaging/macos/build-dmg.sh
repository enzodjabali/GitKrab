#!/bin/bash
set -euo pipefail

if [ $# -ne 2 ]; then
  echo "usage: $0 <version> <output folder>" >&2
  exit 2
fi

version=$1
output=$2
root=$(cd "$(dirname "$0")/../.." && pwd)
target_folder=${CARGO_TARGET_DIR:-$root/target}
release=${version#v}
bundle_version=${release%%[-+]*}
if ! [[ $bundle_version =~ ^[0-9]+(\.[0-9]+){0,2}$ ]]; then
  echo "$version cannot be used as an application version" >&2
  exit 2
fi

export VERSION="$version"
export MACOSX_DEPLOYMENT_TARGET=11.0
binaries=()
for target in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release --locked --target "$target" --manifest-path "$root/Cargo.toml"
  binaries+=("$target_folder/$target/release/gitrsui")
done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/disk/Gitrsui.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/gitrsui" "${binaries[@]}"
lipo "$app/Contents/MacOS/gitrsui" -verify_arch arm64 x86_64

iconset="$work/Gitrsui.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
  cp "$root/assets/brand/gitrsui-$size.png" "$iconset/icon_${size}x${size}.png"
  cp "$root/assets/brand/gitrsui-$((size * 2)).png" "$iconset/icon_${size}x${size}@2x.png"
done
iconutil --convert icns --output "$app/Contents/Resources/Gitrsui.icns" "$iconset"

sed "s/@VERSION@/$bundle_version/g" "$root/packaging/macos/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"

ln -s /Applications "$work/disk/Applications"
mkdir -p "$output"
dmg="$output/Gitrsui-$release.dmg"
hdiutil create -volname Gitrsui -srcfolder "$work/disk" -fs HFS+ -format UDZO -ov "$dmg"
echo "$dmg"
