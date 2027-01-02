#!/bin/sh
# Builds Flumen.app for Macs with Apple silicon, and a disk image of it to give
# to people.
#   sh scripts/build-mac-app.sh [<folder>]
# Writes Flumen.app, Flumen-<version>-mac-test-<commit>.dmg, SHA256SUMS.txt and
# THIRD-PARTY-NOTICES.html into target/mac, or the folder given.
#
# It needs no Apple developer account. The app is signed "ad hoc": the
# signature shows that nothing in the app changed, but not who made it, so
# macOS stops the app the first time it is opened. installer/mac/Read me
# first.txt, which is in the disk image, says how to allow it.
#
# The app opens the person's real notes, like the Windows setup's: they are in
# ~/Library/Application Support/Flumen. To try a build, start it on another
# folder: open -n target/mac/Flumen.app --args --data-dir /tmp/flumen-test
#
# Needs the command line tools of Xcode 27, Rust 1.98.1 and cargo-about:
#   cargo install cargo-about --version 0.9.3 --locked --features cli
# For the Google sign-in, set FLUMEN_GOOGLE_CLIENT_ID and
# FLUMEN_GOOGLE_CLIENT_SECRET too, as for the Windows setup.
# .github/workflows/mac-app.yml runs this on GitHub's machines.
set -eu
cd "$(dirname "$0")/.."
root=$PWD

out=${1:-target/mac}
mkdir -p "$out"
out=$(cd "$out" && pwd)

if ! cargo about --version >/dev/null 2>&1; then
    echo 'cargo-about is missing. Install it with: cargo install cargo-about --version 0.9.3 --locked --features cli' >&2
    exit 1
fi
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' crates/flumen/Cargo.toml | head -n 1)
if [ -z "$version" ]; then
    echo 'no version in crates/flumen/Cargo.toml' >&2
    exit 1
fi
# A clone with only the newest commit would count one.
if [ "$(git rev-parse --is-shallow-repository)" = true ]; then
    echo 'This clone lacks the older commits. Get them with: git fetch --unshallow' >&2
    exit 1
fi
build=$(git rev-list --count HEAD)
commit=$(git rev-parse --short=7 HEAD)
[ -z "$(git status --porcelain)" ] || commit="$commit-changed"

sh scripts/fetch-pdfium.sh

# --- The program ---

# Rust and C both write the place of their source files into a program. These
# give the parts of it that name this computer's user another name. The last
# one that fits a path counts.
cargo_home=${CARGO_HOME:-$HOME/.cargo}
sep=$(printf '\037')
CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=/home${sep}--remap-path-prefix=$cargo_home=/cargo${sep}--remap-path-prefix=$root=/flumen"
CFLAGS="-ffile-prefix-map=$HOME=/home"
export CARGO_ENCODED_RUSTFLAGS CFLAGS
export MACOSX_DEPLOYMENT_TARGET=15.0
export CARGO_PROFILE_RELEASE_DEBUG=false CARGO_PROFILE_RELEASE_STRIP=symbols
# A build without this opens Flumen-dev, so work in progress never touches real
# notes. See crates/flumen-mcp/src/data_dir.rs.
export FLUMEN_INSTALLER_BUILD=1
# A folder of its own, so the build above never replaces target/release.
# flumen-cli is the flumen command, which AI apps with a terminal run.
cargo build --release --locked -p flumen -p flumen-cli --bin flumen --bin flumen-cli \
    --target-dir target/mac-build

# --- The third-party notices ---

# They list what is in the app, so the command may not hold more than that.
for crate in flumen flumen-cli; do
    cargo tree --locked -e normal --prefix none --no-dedupe --target aarch64-apple-darwin \
        -p "$crate" >"target/mac-build/$crate-crates.txt"
done
more=$(grep -v '^flumen-cli ' target/mac-build/flumen-cli-crates.txt |
    grep -v -x -F -f target/mac-build/flumen-crates.txt || true)
if [ -n "$more" ]; then
    echo "The notices would leave out crates only the flumen command has: $more" >&2
    exit 1
fi

# The same licences are accepted as for Windows, in installer/about.toml.
notices="$out/THIRD-PARTY-NOTICES.html"
cargo about generate --locked --config installer/about.toml --target aarch64-apple-darwin \
    --manifest-path crates/flumen/Cargo.toml --fail -o "$notices" installer/mac/about.hbs
# FreeType's license is in Latin-1. Where the locale is UTF-8, as on GitHub's
# machines, sed stops at a byte that isn't.
as_html() {
    from=UTF-8
    iconv -f UTF-8 -t UTF-8 "$1" >/dev/null 2>&1 || from=ISO-8859-1
    iconv -f "$from" -t UTF-8 "$1" | LC_ALL=C sed 's/&/\&amp;/g; s/</\&lt;/g; s/>/\&gt;/g'
}
{
    echo '<h2 id="pdfium">PDFium</h2>'
    echo '<p>Flumen uses the build of PDFium from <a href="https://github.com/bblanchon/pdfium-binaries">pdfium-binaries</a>, unchanged. These are its license, the license of that build, and those of the libraries in it.</p>'
    for file in target/pdfium/licenses/pdfium.txt target/pdfium/LICENSE target/pdfium/licenses/*; do
        name=$(basename "$file")
        case $name in
        LICENSE) name=pdfium-binaries ;;
        *) name=${name%.*} ;;
        esac
        # PDFium's own comes first, not again among the others.
        if [ "$name" = pdfium ]; then
            [ -z "${pdfium_done:-}" ] || continue
            pdfium_done=1
        fi
        printf '<h3>%s</h3>\n<pre>' "$name"
        as_html "$file"
        echo '</pre>'
    done
    echo '<h2 id="phosphor">Phosphor icons</h2>'
    printf '<pre>'
    as_html installer/notices/phosphor.txt
    echo '</pre>'
    echo '</body>'
    echo '</html>'
} >>"$notices"

# --- Flumen.app ---

app="$out/Flumen.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers" "$app/Contents/Frameworks" \
    "$app/Contents/Resources"
sed "s/>VERSION</>$version</; s/>BUILD</>$build</" installer/mac/Info.plist >"$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"
cp target/mac-build/release/flumen "$app/Contents/MacOS/Flumen"
# Not beside the app's own program: a Mac takes Flumen and flumen for one name.
cp target/mac-build/release/flumen-cli "$app/Contents/Helpers/flumen"
cp target/pdfium/lib/libpdfium.dylib "$app/Contents/Frameworks/"
cp installer/mac/Flumen.icns "$app/Contents/Resources/"
cp LICENSE-BINARY.txt "$app/Contents/Resources/LICENSE.txt"
cp "$notices" "$app/Contents/Resources/"

# What is inside goes first: the app's signature covers it.
codesign --force --sign - --timestamp=none "$app/Contents/Frameworks/libpdfium.dylib"
codesign --force --sign - --timestamp=none --identifier app.flumennote.flumen.command \
    "$app/Contents/Helpers/flumen"
codesign --force --sign - --timestamp=none "$app"
codesign --verify --deep --strict "$app"

# --- The disk image ---

name="Flumen-$version-mac-test-$commit.dmg"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
chmod 755 "$stage"
ditto "$app" "$stage/Flumen.app"
ln -s /Applications "$stage/Applications"
cp "installer/mac/Read me first.txt" "$stage/"
mkdir "$stage/Licenses"
cp LICENSE-BINARY.txt "$stage/Licenses/LICENSE.txt"
cp "$notices" "$stage/Licenses/"

# Nothing in it may tell whose computer it was built on. PDFium names the
# folders of the GitHub machine it was built on, and what Flumen tells AI apps
# has /Users/me and /Users/you as examples, which are nobody's.
homes=$(LC_ALL=C grep -r -a -h -o '/Users/[A-Za-z0-9._-]*' "$stage" | sort -u |
    grep -v -x -e '/Users/runner' -e '/Users/me' -e '/Users/you' || true)
if [ -n "$homes" ]; then
    echo "The app names a home folder: $homes" >&2
    exit 1
fi
if [ -z "${CI:-}" ]; then
    for person in "$(id -un)" "$(id -F)"; do
        if [ -n "$person" ] && LC_ALL=C grep -r -a -q -F -- "$person" "$stage"; then
            echo "The app holds the name of this computer's user." >&2
            exit 1
        fi
    done
fi

rm -f "$out"/Flumen-*.dmg
# hdiutil's own guess at the size is too small for some, and then it stops with
# "No space left on device". Room that stays empty takes next to none in the file.
size=$(($(du -sm "$stage" | cut -f1) + 64))
hdiutil create -quiet -size "${size}m" -volname Flumen -srcfolder "$stage" -fs APFS -format ULMO "$out/$name"
(cd "$out" && shasum -a 256 "$name" >SHA256SUMS.txt)
echo "$out/$name"
