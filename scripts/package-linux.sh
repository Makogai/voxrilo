#!/bin/sh
# Builds dist/Voxrilo-<version>-linux-x86_64 as .AppImage, .deb and .tar.gz.
# Run it on Ubuntu 22.04: the program needs at least the C library it is built with.
# Needs cmake, libasound2-dev, squashfs-tools and the Vulkan SDK in VULKAN_SDK.
set -eu
cd "$(dirname "$0")/.."
[ -f third_party/whisper.cpp/CMakeLists.txt ] || sh scripts/fetch-whisper.sh
id=io.github.makogai.Voxrilo
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
name=Voxrilo-$version-linux-x86_64
target=${CARGO_TARGET_DIR:-target}
# The same files give the same packages.
SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct 2>/dev/null || date +%s)}
export SOURCE_DATE_EPOCH
# No folder names of this computer in the program.
here=$(pwd -P)
cargo_home=${CARGO_HOME:-$HOME/.cargo}
export RUSTFLAGS="--remap-path-prefix=$here=voxrilo --remap-path-prefix=$cargo_home=cargo"
export CFLAGS="-ffile-prefix-map=$here=voxrilo -ffile-prefix-map=$target=target"
export CXXFLAGS="$CFLAGS"

cargo build --release --locked -p voxrilo
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/root
share=$root/usr/share
install -Dm755 "$target/release/voxrilo" "$root/usr/bin/voxrilo"
strip "$root/usr/bin/voxrilo"
install -Dm644 "packaging/linux/$id.desktop" "$share/applications/$id.desktop"
install -Dm644 crates/voxrilo-linux/assets/voxrilo.svg "$share/icons/hicolor/scalable/apps/$id.svg"
install -d "$share/metainfo" "$share/doc/voxrilo"
sed "s/@VERSION@/$version/; s/@DATE@/$(date -u -d "@$SOURCE_DATE_EPOCH" +%F)/" \
    "packaging/linux/$id.metainfo.xml" > "$share/metainfo/$id.metainfo.xml"
python3 scripts/notices.py x86_64-unknown-linux-gnu "$share/doc/voxrilo/copyright"
chmod 644 "$share/metainfo/$id.metainfo.xml" "$share/doc/voxrilo/copyright"
mkdir -p dist

tar -C "$root/usr" --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" \
    --transform "s,^\.,$name," -czf "dist/$name.tar.gz" .

mkdir "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: voxrilo
Version: $version
Architecture: amd64
Maintainer: Makogai <noreply@github.com>
Homepage: https://makogai.github.io/voxrilo/
Section: utils
Priority: optional
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libc6 (>= 2.35), libstdc++6 (>= 12), libasound2t64 | libasound2
Recommends: at-spi2-core, xdg-utils, xdg-desktop-portal, libvulkan1
Description: Dictation for every app
 Press a shortcut, speak, and your words appear where the cursor is.
 Speech is recognized on this computer.
CONTROL
dpkg-deb --root-owner-group -Zxz --build "$root" "dist/$name.deb" >/dev/null
rm -r "$root/DEBIAN"

runtime=$target/appimage-runtime-20251108
if ! [ -f "$runtime" ]; then
    curl -fsSL -o "$work/runtime" \
        https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
    mv "$work/runtime" "$runtime"
fi
echo "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d  $runtime" | sha256sum -c --quiet
ln -s usr/bin/voxrilo "$root/AppRun"
ln -s "usr/share/applications/$id.desktop" "$root/$id.desktop"
ln -s "usr/share/icons/hicolor/scalable/apps/$id.svg" "$root/$id.svg"
ln -s "$id.svg" "$root/.DirIcon"
# Its times come from SOURCE_DATE_EPOCH.
mksquashfs "$root" "$work/files" -root-owned -noappend -no-xattrs -comp zstd -quiet -no-progress
cat "$runtime" "$work/files" > "dist/$name.AppImage"
chmod 755 "dist/$name.AppImage"
ls -l dist/"$name".*
