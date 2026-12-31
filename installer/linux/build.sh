#!/usr/bin/env bash
# Builds Farpane's AppImage, .deb, .rpm and .flatpak, inside a Debian 13 container. It writes to
# /appimage:
#
#   Farpane-<version>-x86_64.AppImage
#   Farpane-<version>-amd64.deb         these two by `packages.sh`
#   Farpane-<version>-x86_64.rpm
#   Farpane-<version>-x86_64.flatpak    out of the .deb, by `flatpak.sh`
#   SHA256SUMS                          of all four
#   download/                           what was fetched, each checked by its sum
#
# From the root of the repository, in PowerShell (JOBS should match --cpus):
#
#   docker run --rm --cpus 4 -e JOBS=4 -v "${PWD}:/src:ro" -v "${PWD}/target/linux-ffmpeg:/out" -v "${PWD}/target/linux-appimage:/appimage" -v farpane-appimage-cargo:/cargo -v farpane-appimage-target:/build-target debian@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c bash /src/installer/linux/build.sh
#
# The two named volumes only keep the toolchain, the crates and what was compiled
# for the next build. FFmpeg's libraries are built first, by `ffmpeg.sh`, if
# /out does not hold those of the `ffmpeg.sh` that is here.
#
# `-AcceptedFile <file>` after `build.sh` is given to `installer/licenses.ps1`,
# for a build to try out. What is given to others is built without it.
#
# Updates inside the app. The program asks a feed for newer versions only if this was
# set as it was built (give docker `-e FARPANE_UPDATE_FEED=...`), and otherwise only
# opens the release page:
#
#   FARPANE_UPDATE_FEED  the address of the feed, https://...
#
#   build.sh -DownloadFrom <https://.../>
#
# also writes, beside the AppImage, feed-linux-x86_64.json: the feed for this version,
# where the AppImage is at <DownloadFrom>/<its name>, with its size and SHA-256. Fill
# in "notes", add the other system's entry from its own file, and put it at
# FARPANE_UPDATE_FEED. Nothing is uploaded. Farpane takes the
# feed only once `release.ps1` has signed what it offers.
set -euo pipefail

# The image of the command above is that of `ffmpeg.sh`: Debian 13, whose glibc,
# 2.41, is the oldest among the supported systems (see there). The build says at
# its end which glibc versions the program and the libraries need.

RUST=1.100.1
RUSTUP=1.29.4
RUSTUP_SHA256=dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13
# For `installer/licenses.ps1`.
PWSH=7.6.11
PWSH_SHA256=8c0150127a24e1d2058b725d205fde9c64217934f9ff7bb1b5e14ccc68a2d798

# The static type 2 runtime, which needs no libfuse2 on the user's system. It is
# taken from the release `continuous`, which its project replaces with each
# change, so the file that matches this sum can go away. The one in `download/`
# is then still used. The sum is of the build of commit RUNTIME_COMMIT, whose
# signature was good for the key 570C 77AC EA40 C0F1 B758 902C BF96 CCA5 6490 F695
# (`signing-pubkey.asc` of that repository).
RUNTIME_URL=https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64
RUNTIME_SHA256=617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46
RUNTIME_COMMIT=fedfad51acc2860b2916a1eef32ba4a500ff31ef

# What the runtime has linked into it. libfuse and squashfuse are pinned by its
# `scripts/common/install-dependencies.sh`. The other four are Alpine 3.21's
# packages, at the versions that the log of the release's own build (GitHub
# Actions run 39320578745) says it installed.
FUSE=3.15.0
SQUASHFUSE=0.5.2
ZSTD=1.5.6
ZLIB=1.3.2
MIMALLOC=2.1.7
MUSL=1.2.5

fail() {
    echo "build.sh: $*" >&2
    exit 1
}

accepted=
download_from=
while [ $# -gt 0 ]; do
    case $1 in
        -AcceptedFile)
            [ $# -ge 2 ] || fail "-AcceptedFile needs a file"
            [ -f "$2" ] || fail "there is no file $2"
            accepted=$(readlink -f "$2")
            shift 2
            ;;
        -DownloadFrom)
            [ $# -ge 2 ] || fail "-DownloadFrom needs an address"
            download_from=${2%/}
            shift 2
            ;;
        *) fail "unknown argument $1" ;;
    esac
done
if [ -n "$download_from" ]; then
    [ -n "${FARPANE_UPDATE_FEED:-}" ] || fail "set FARPANE_UPDATE_FEED, or the build does not update itself"
fi

here=$(cd "$(dirname "$0")" && pwd)
src=$(cd "$here/../.." && pwd)
out=/appimage
ffmpeg_out=/out
[ -d "$out" ] || fail "mount target/linux-appimage as $out"
[ -f "$src/Cargo.lock" ] || fail "mount the repository as the folder above installer/linux"
# A shell script with Windows' line ends does not run.
! grep -l $'\r' "$here/AppRun" "$here/farpane.desktop" "$here/ffmpeg.sh" "$here/packages.sh" "$here/flatpak.sh" "$here/farpane.metainfo.xml" || fail "these have CRLF line ends"

export DEBIAN_FRONTEND=noninteractive
apt-get update -q
# The second to fourth lines are what GPUI's windows are built against, as in
# .github/workflows/ci.yml. libva is what FFmpeg's libraries are linked to, whose
# packages the .deb has to name.
apt-get install -qy --no-install-recommends \
    build-essential ca-certificates curl git pkg-config clang cmake \
    libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libx11-xcb-dev \
    libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcb-xkb-dev \
    libfontconfig-dev libfreetype-dev libvulkan-dev libssl-dev libasound2-dev libdbus-1-dev \
    libxkbcommon-x11-0 libxcb-xkb1 patchelf libicu76 squashfs-tools librsvg2-bin desktop-file-utils \
    dpkg-dev rpm libva2 libva-drm2 flatpak appstream appstream-compose librsvg2-common \
    ${download_from:+jq}

download=$out/download
mkdir -p "$download"

# A file that is there already is used as it is. Either way its sum is checked.
fetch() {
    local file=$download/$1 url=$2 sum=$3
    if [ ! -f "$file" ]; then
        curl -sSfL --retry 3 -o "$file.part" "$url"
        mv "$file.part" "$file"
    fi
    echo "$sum  $file" | sha256sum -c - || fail "$1 is not the expected one. Delete $file to fetch it again"
}

fetch "rustup-init-$RUSTUP" \
    "https://static.rust-lang.org/rustup/archive/$RUSTUP/x86_64-unknown-linux-gnu/rustup-init" "$RUSTUP_SHA256"
fetch "powershell-$PWSH.tar.gz" \
    "https://github.com/PowerShell/PowerShell/releases/download/v$PWSH/powershell-$PWSH-linux-x64.tar.gz" "$PWSH_SHA256"
fetch "runtime-x86_64-${RUNTIME_SHA256:0:12}" "$RUNTIME_URL" "$RUNTIME_SHA256"
fetch "type2-runtime-$RUNTIME_COMMIT.tar.gz" \
    "https://github.com/AppImage/type2-runtime/archive/$RUNTIME_COMMIT.tar.gz" \
    e27ea3c837e9c660e1a9a2993b673ae93bbb53077330efba8654031e302d4e8e
fetch "fuse-$FUSE.tar.xz" \
    "https://github.com/libfuse/libfuse/releases/download/fuse-$FUSE/fuse-$FUSE.tar.xz" \
    70589cfd5e1cff7ccd6ac91c86c01be340b227285c5e200baa284e401eea2ca0
fetch "squashfuse-$SQUASHFUSE.tar.gz" \
    "https://github.com/vasi/squashfuse/archive/$SQUASHFUSE.tar.gz" \
    db0238c5981dabbd80ee09ae15387f390091668ca060a7bc38047912491443d3
fetch "zstd-$ZSTD-LICENSE" "https://raw.githubusercontent.com/facebook/zstd/v$ZSTD/LICENSE" \
    7055266497633c9025b777c78eb7235af13922117480ed5c674677adc381c9d8
fetch "zlib-$ZLIB-LICENSE" "https://raw.githubusercontent.com/madler/zlib/v$ZLIB/LICENSE" \
    e32ff4e00d9d94930537635291da39e7e612703334bf6fde8c7f1686fe8a45a2
fetch "mimalloc-$MIMALLOC-LICENSE" "https://raw.githubusercontent.com/microsoft/mimalloc/v$MIMALLOC/LICENSE" \
    19c99805e7a44a34b297a75d1edea9985e300066dfc024d5c99d4236d4573b5d
fetch "musl-$MUSL.tar.gz" "https://musl.libc.org/releases/musl-$MUSL.tar.gz" \
    a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4

# The same paths in every build, as some end up in the program.
# The target folder is named after the system, as Cargo does not notice another
# one, and would link what an earlier system's compiler made.
. /etc/os-release
export CARGO_HOME=/cargo RUSTUP_HOME=/cargo/rustup CARGO_TARGET_DIR=/build-target/$ID-$VERSION_CODENAME
export PATH=$CARGO_HOME/bin:$PATH
if [ ! -x "$CARGO_HOME/bin/rustup" ]; then
    install -m 755 "$download/rustup-init-$RUSTUP" /tmp/rustup-init
    /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain none
fi
export RUSTUP_TOOLCHAIN=$RUST
# One that is there needs no question to Rust's server.
rustc --version 2>/dev/null | grep -qF "rustc $RUST " || rustup toolchain install "$RUST" --profile minimal
# Cargo reads the settings of the folder it is started in.
cd "$src"

pwsh=/opt/powershell
mkdir -p "$pwsh"
tar -xzf "$download/powershell-$PWSH.tar.gz" -C "$pwsh"
chmod 755 "$pwsh/pwsh"

# The licenses come before the long build, so that a refused one is told at once.
work=$(mktemp -d)
licenses_options=(-Target x86_64-unknown-linux-gnu -Output "$work/CRATES.txt")
if [ -n "$accepted" ]; then
    echo "build.sh: WARNING: licenses are accepted by $accepted. Do not give this build to others."
    licenses_options+=(-AcceptedFile "$accepted")
fi
"$pwsh/pwsh" -NoProfile -NonInteractive -File "$src/installer/licenses.ps1" "${licenses_options[@]}"

# Only FFmpeg's libraries of the script that is here.
libraries=$(sed -n 's/^LIBRARIES="\(.*\)"$/\1/p' "$here/ffmpeg.sh")
[ -n "$libraries" ] || fail "ffmpeg.sh has no LIBRARIES= line"
ffmpeg_is_current() {
    local library
    cmp -s "$ffmpeg_out/source/ffmpeg.sh" "$here/ffmpeg.sh" || return 1
    for library in $libraries; do
        [ -f "$ffmpeg_out/ffmpeg/$library" ] || return 1
    done
    [ -f "$ffmpeg_out/BUILD.txt" ]
}
if ! ffmpeg_is_current; then
    [ -d "$ffmpeg_out" ] || fail "mount target/linux-ffmpeg as $ffmpeg_out"
    bash "$here/ffmpeg.sh"
fi
# Only FFmpeg's LGPL build may go with Farpane as it is.
for library in $libraries; do
    ! grep -qaE -- '--enable-(gpl|nonfree)' "$ffmpeg_out/ffmpeg/$library" || fail "$library is not FFmpeg's LGPL build"
done

# For the log and the diagnostics file. A build of changes that are in no commit says so.
FARPANE_COMMIT=$(git -c safe.directory='*' -C "$src" describe --always --abbrev=7 '--exclude=*' --dirty=+changes 2>/dev/null || true)
export FARPANE_COMMIT
cargo build --release --locked -p farpane ${JOBS:+-j "$JOBS"}
version=$(cargo pkgid --locked -p farpane | sed 's/.*[#@]//')

app=/tmp/AppDir
rm -rf "$app"
mkdir -p "$app/usr/bin/ffmpeg" "$app/usr/share/applications" \
    "$app/usr/share/icons/hicolor/scalable/apps" "$app/usr/share/icons/hicolor/256x256/apps"

install -m 755 "$CARGO_TARGET_DIR/release/farpane" "$app/usr/bin/farpane"
strip --strip-unneeded "$app/usr/bin/farpane"
# See below, at the libraries for a system that lacks them.
patchelf --set-rpath '$ORIGIN/lib' "$app/usr/bin/farpane"
install -m 755 "$here/AppRun" "$app/AppRun"

for library in $libraries; do
    install -m 644 "$ffmpeg_out/ffmpeg/$library" "$app/usr/bin/ffmpeg/$library"
done
install -m 644 "$ffmpeg_out/ffmpeg/COPYING.LGPLv2.1" "$ffmpeg_out/ffmpeg/nv-codec-headers-LICENSE.txt" \
    "$ffmpeg_out/ffmpeg/CONFIGURATION.txt" "$app/usr/bin/ffmpeg/"

# For a system that lacks libxkbcommon-x11, which the program needs and a default
# Ubuntu 26.04 does not have. The copy is used only there, without an environment
# variable, so nothing of this reaches the programs that Farpane starts.
#
# The loader looks in the folders of a RUNPATH before the system's, so a copy
# must not be where a system that has the library would find it. So usr/bin has
# none. There are two more places for the program instead, with links to the same
# files and the copies in `lib` beside it ($ORIGIN/lib). AppRun starts the one
# that fits.
#
#   run-no-xkb/       the system lacks libxkbcommon-x11 and has libxcb-xkb
#   run-no-xkb-xcb/   it lacks both
#
# libxkbcommon-x11 and libxkbcommon must be of one version, as their packages
# require: an older x11 one with a newer libxkbcommon crashed as soon as it read
# the X server's keymap. So where the system lacks libxkbcommon-x11, both come
# from here.
#
# libva, which FFmpeg's libraries need, has no copy: every supported system has
# it in a default installation. Without it Farpane runs, and says that FFmpeg is
# not found.
fallback=$app/usr/lib/farpane-fallback
spare=$fallback/libs
mkdir -p "$spare"
# A real file under the name that is loaded, not a link.
for library in libxkbcommon.so.0 libxkbcommon-x11.so.0 libxcb-xkb.so.1; do
    install -m 644 "$(readlink -f "/usr/lib/x86_64-linux-gnu/$library")" "$spare/$library"
done
# libxcb-xkb is what libxkbcommon-x11 needs, and is looked for beside it first.
patchelf --set-rpath '$ORIGIN' "$spare/libxkbcommon-x11.so.0"

for place in "$fallback/run-no-xkb" "$fallback/run-no-xkb-xcb"; do
    mkdir -p "$place/ffmpeg" "$place/lib"
    ln "$app/usr/bin/farpane" "$place/farpane"
    for library in $libraries; do
        ln "$app/usr/bin/ffmpeg/$library" "$place/ffmpeg/$library"
    done
    ln "$spare/libxkbcommon.so.0" "$spare/libxkbcommon-x11.so.0" "$place/lib/"
done
ln "$spare/libxcb-xkb.so.1" "$fallback/run-no-xkb-xcb/lib/"

# The desktop's files.
desktop-file-validate "$here/farpane.desktop"
install -m 644 "$here/farpane.desktop" "$app/usr/share/applications/farpane.desktop"
install -m 644 "$here/farpane.desktop" "$app/farpane.desktop"
icon=$src/crates/farpane/icons/farpane.svg
install -m 644 "$icon" "$app/usr/share/icons/hicolor/scalable/apps/farpane.svg"
rsvg-convert -w 256 -h 256 "$icon" -o "$app/usr/share/icons/hicolor/256x256/apps/farpane.png"
install -m 644 "$app/usr/share/icons/hicolor/256x256/apps/farpane.png" "$app/farpane.png"
ln -s farpane.png "$app/.DirIcon"

# Notices, licenses and the source that they promise.
doc=$app/usr/share/doc/farpane
mkdir -p "$doc/licenses/runtime" "$doc/source/runtime"
install -m 644 "$src/LICENSE" "$src/THIRD_PARTY_NOTICES.md" "$doc/"
install -m 644 "$here/NOTICES.md" "$doc/NOTICES-LINUX.md"
install -m 644 "$work/CRATES.txt" "$doc/licenses/CRATES.txt"
install -m 644 "$src/crates/farpane/fonts/OFL.txt" "$doc/licenses/Geist-OFL.txt"
install -m 644 /usr/share/doc/libxkbcommon-x11-0/copyright "$doc/licenses/libxkbcommon-COPYING.txt"
install -m 644 /usr/share/doc/libxcb-xkb1/copyright "$doc/licenses/libxcb-COPYING.txt"
install -m 644 "$ffmpeg_out"/source/* "$ffmpeg_out/BUILD.txt" "$doc/source/"

runtime=$doc/licenses/runtime
from_archive() {
    tar -xOf "$download/$1" "$2" >"$runtime/$3"
    [ -s "$runtime/$3" ] || fail "$1 has no $2"
}
from_archive "type2-runtime-$RUNTIME_COMMIT.tar.gz" "type2-runtime-$RUNTIME_COMMIT/LICENSE" type2-runtime-LICENSE.txt
from_archive "fuse-$FUSE.tar.xz" "fuse-$FUSE/LICENSE" libfuse-LICENSE.txt
from_archive "fuse-$FUSE.tar.xz" "fuse-$FUSE/LGPL2.txt" libfuse-LGPL2.txt
from_archive "squashfuse-$SQUASHFUSE.tar.gz" "squashfuse-$SQUASHFUSE/LICENSE" squashfuse-LICENSE.txt
from_archive "musl-$MUSL.tar.gz" "musl-$MUSL/COPYRIGHT" musl-COPYRIGHT.txt
install -m 644 "$download/zstd-$ZSTD-LICENSE" "$runtime/zstd-LICENSE.txt"
install -m 644 "$download/zlib-$ZLIB-LICENSE" "$runtime/zlib-LICENSE.txt"
install -m 644 "$download/mimalloc-$MIMALLOC-LICENSE" "$runtime/mimalloc-LICENSE.txt"
cat >"$runtime/VERSIONS.txt" <<EOF
The AppImage runtime, built from https://github.com/AppImage/type2-runtime at
commit $RUNTIME_COMMIT, has these linked into it:

libfuse $FUSE (with the project's patch), squashfuse $SQUASHFUSE,
zstd $ZSTD, zlib $ZLIB, mimalloc $MIMALLOC and musl $MUSL.

usr/share/doc/farpane/source/runtime has the runtime's source, with its patch and
its build scripts, and libfuse's, which is under the LGPL.
EOF
install -m 644 "$download/type2-runtime-$RUNTIME_COMMIT.tar.gz" "$download/fuse-$FUSE.tar.xz" "$doc/source/runtime/"

# One time for every file, that of the commit, so that the same files give the
# same AppImage.
if [ -z "${SOURCE_DATE_EPOCH:-}" ]; then
    SOURCE_DATE_EPOCH=$(git -c safe.directory='*' -C "$src" log -1 --format=%ct 2>/dev/null || echo 0)
fi
export SOURCE_DATE_EPOCH
find "$app" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +

name=Farpane-$version-x86_64.AppImage
# What the AppImage is: the runtime, and behind it the file system that it mounts.
mksquashfs "$app" /tmp/farpane.squashfs -root-owned -noappend -no-xattrs \
    -comp zstd -Xcompression-level 19 -b 131072 -no-progress ${JOBS:+-processors "$JOBS"}
cat "$download/runtime-x86_64-${RUNTIME_SHA256:0:12}" /tmp/farpane.squashfs >"$out/$name"
chmod 755 "$out/$name"
bash "$here/packages.sh" "$version" "$CARGO_TARGET_DIR/release/farpane" "$app" "$out"
bash "$here/flatpak.sh" "$version" "$out"
(cd "$out" && sha256sum "Farpane-$version"-* >SHA256SUMS)

echo "build.sh: $name, $(stat -c %s "$out/$name") bytes"
cat "$out/SHA256SUMS"
if [ -n "$download_from" ]; then
    jq -n --arg version "$version" --arg date "$(date +%F)" --arg url "$download_from/$name" \
        --argjson size "$(stat -c %s "$out/$name")" \
        --arg sha256 "$(sha256sum "$out/$name" | cut -d' ' -f1)" \
        '{version: $version, date: $date, notes: [],
          files: {"linux-x86_64": {url: $url, size: $size, sha256: $sha256}}}' \
        >"$out/feed-linux-x86_64.json"
    echo "build.sh: $out/feed-linux-x86_64.json"
fi
echo "build.sh: copies for a system that lacks them, from these packages:"
dpkg-query -W -f='  ${Package} ${Version}\n' libxkbcommon0 libxkbcommon-x11-0 libxcb-xkb1
echo "build.sh: farpane needs:"
readelf -d "$app/usr/bin/farpane" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/  \1/p'
# The loader refuses a file only over a version that is not marked weak. Rust's
# standard library asks weakly for functions that an older glibc may lack.
echo "build.sh: highest glibc version that the loader insists on:"
for file in "$app/usr/bin/farpane" "$app"/usr/bin/ffmpeg/*.so* "$spare"/*.so*; do
    echo "  ${file##*/}: $(readelf -VW "$file" | grep -o 'Name: GLIBC_[0-9.]* *Flags: none' |
        grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1)"
done
[ -z "$accepted" ] || echo "build.sh: WARNING: built with licenses accepted by $accepted. Do not give it to others."
