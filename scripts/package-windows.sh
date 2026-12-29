#!/bin/sh
# Packs target/release/voxrilo.exe as dist/Voxrilo-Setup.exe and as a zip.
# Run it in Git Bash after `cargo build --release`.
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
rm -rf dist/pack
mkdir -p dist/pack
cp target/release/voxrilo.exe dist/pack/Voxrilo.exe
python scripts/notices.py x86_64-pc-windows-msvc dist/pack/THIRD-PARTY-NOTICES.txt

nsis=target/nsis-3.11
if ! [ -d "$nsis" ]; then
    curl -fsSL -A curl -o target/nsis.zip \
        https://downloads.sourceforge.net/project/nsis/NSIS%203/3.11/nsis-3.11.zip
    echo "c7d27f780ddb6cffb4730138cd1591e841f4b7edb155856901cdf5f214394fa1  target/nsis.zip" | sha256sum -c
    7z x -y -otarget target/nsis.zip >/dev/null
    rm target/nsis.zip
fi
"$nsis/makensis.exe" -V2 -WX "-DVERSION=$version" "-DFILES=$(cygpath -w "$PWD/dist/pack")" \
    "-DOUTPUT=$(cygpath -w "$PWD/dist/Voxrilo-Setup.exe")" packaging/windows/setup.nsi

rm -f dist/Voxrilo-windows-x64.zip
(cd dist/pack && 7z a -mx=9 ../Voxrilo-windows-x64.zip . >/dev/null)
ls -l dist/Voxrilo-Setup.exe dist/Voxrilo-windows-x64.zip
