#!/bin/bash
set -euo pipefail

if [ $# -ne 4 ]; then
  echo "usage: $0 <version> <debian architecture> <gitkrab binary> <output folder>" >&2
  exit 2
fi

version=$1
architecture=$2
binary=$3
output=$4
root=$(cd "$(dirname "$0")/../.." && pwd)
maintainer="Enzo DJABALI <enzo.djabali@giepointvision.fr>"
previous_package=gitrsui
icon_sizes="16 24 32 48 64 128 256 512"

package_version=${version#v}
package_version=${package_version//-/\~}
if ! [[ $package_version =~ ^[0-9][A-Za-z0-9.+~]*$ ]]; then
  echo "$version cannot be used as a package version" >&2
  exit 2
fi
if ! [[ $architecture =~ ^[a-z0-9]+$ ]]; then
  echo "$architecture is not a Debian architecture" >&2
  exit 2
fi
if [ ! -x "$binary" ]; then
  echo "$binary is not an executable" >&2
  exit 2
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
package="$work/debian/gitkrab"

install -D -m 0755 "$binary" "$package/usr/bin/gitkrab"
install -D -m 0644 "$root/packaging/linux/gitkrab.desktop" "$package/usr/share/applications/gitkrab.desktop"
for size in $icon_sizes; do
  install -D -m 0644 "$root/assets/brand/gitkrab-$size.png" \
    "$package/usr/share/icons/hicolor/${size}x${size}/apps/gitkrab.png"
done
install -D -m 0644 "$root/packaging/linux/copyright" "$package/usr/share/doc/gitkrab/copyright"
cat > "$work/changelog" <<EOF
gitkrab ($package_version) stable; urgency=medium

  * Release $package_version.

 -- $maintainer  $(date -R)
EOF
gzip -9n "$work/changelog"
install -m 0644 "$work/changelog.gz" "$package/usr/share/doc/gitkrab/changelog.gz"
find "$package" -type d -exec chmod 0755 {} +
mkdir -m 0755 "$package/DEBIAN"

touch "$work/debian/control"
libraries=$(cd "$work" && DEB_HOST_ARCH="$architecture" dpkg-shlibdeps -O -edebian/gitkrab/usr/bin/gitkrab |
  sed -n 's/^shlibs:Depends=//p')
if [ -z "$libraries" ]; then
  echo "the shared libraries of $binary could not be resolved" >&2
  exit 1
fi

installed_size=$(du -sk --exclude=DEBIAN "$package" | cut -f1)
cat > "$package/DEBIAN/control" <<EOF
Package: gitkrab
Version: $package_version
Architecture: $architecture
Maintainer: $maintainer
Installed-Size: $installed_size
Depends: git, $libraries, libvulkan1, libwayland-client0
Recommends: mesa-vulkan-drivers, xdg-utils, wl-clipboard, xclip
Conflicts: $previous_package
Replaces: $previous_package
Section: vcs
Priority: optional
Description: Desktop Git client with a visual commit graph
 GitKrab shows the history of a repository as a graph and lets you
 stage, commit, branch, merge, rebase, stash and sync with remotes.
EOF

mkdir -p "$output"
deb="$output/gitkrab_${package_version}_${architecture}.deb"
dpkg-deb --root-owner-group -Zxz --build "$package" "$deb"
echo "$deb"
