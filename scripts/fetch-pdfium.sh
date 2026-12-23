#!/bin/sh
# Fetches the pinned PDFium build for a Mac into target/pdfium, once.
#   sh scripts/fetch-pdfium.sh
# The release, its file, and the file's SHA-256 are pinned below. A download
# whose hash differs is refused and deleted, and nothing is unpacked from it.
# The crate's build script copies target/pdfium/lib/libpdfium.dylib next to
# every built flumen.
#
# It is the release scripts/fetch-pdfium.ps1 fetches for Windows, and the one
# pdfium-render's `pdfium_8125` feature in crates/flumen/Cargo.toml matches.
# Change all three together.
set -eu
cd "$(dirname "$0")/.."

release='chromium/8125'
file='pdfium-mac-arm64.tgz'
sha256='4939bd935ac83ddc09a3a4f038bc43a19cea1660316a3667f26cb07a070e139d'
url="https://github.com/bblanchon/pdfium-binaries/releases/download/$release/$file"

dir='target/pdfium'
library="$dir/lib/libpdfium.dylib"
stamp="$dir/release.txt"
want="$release $sha256"
if [ -f "$library" ] && [ -f "$stamp" ] && [ "$(cat "$stamp")" = "$want" ]; then
    exit 0
fi

mkdir -p "$dir"
download="$dir/$file"
echo "Fetching PDFium $release"
curl --fail --silent --show-error --location --output "$download" "$url"
got=$(shasum -a 256 "$download" | cut -d ' ' -f 1)
if [ "$got" != "$sha256" ]; then
    rm -f "$download"
    echo "PDFium download from $url has SHA-256 $got, not the pinned $sha256. Refused." >&2
    exit 1
fi
# The stamp says a whole unpack finished, so it goes before anything is
# unpacked and comes back only once the library is there: a run stopped
# halfway leaves no stamp, and the next run unpacks again.
rm -f "$stamp"
rm -rf "$dir/lib" "$dir/licenses"
tar -xzf "$download" -C "$dir" lib/libpdfium.dylib LICENSE VERSION licenses
rm -f "$download"
if [ ! -f "$library" ]; then
    echo "$file holds no lib/libpdfium.dylib" >&2
    exit 1
fi
printf '%s' "$want" > "$stamp"
echo "PDFium $release is in $dir"
