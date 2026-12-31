#!/usr/bin/env bash
# Builds the FFmpeg that goes into Farpane's Windows installer, cross-compiled in a
# Debian 13 container. It writes to /out:
#
#   ffmpeg/     the three DLLs, their licenses and how they were configured
#   source/     the source of FFmpeg and of what is compiled into it, and the scripts
#   BUILD.txt   the tools that built them
#
# From the root of the repository, in PowerShell (JOBS should match --cpus):
#
#   docker run --rm --cpus 4 -e JOBS=4 -v "${PWD}/installer:/installer:ro" -v "${PWD}/target/windows-ffmpeg:/out" debian@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c bash /installer/windows/ffmpeg.sh
#
# The same works from a copy of the `source` folder, mounted as /script, with
# `bash /script/ffmpeg.sh`. The archives there are then used instead of downloading
# them.
#
# FFmpeg's and nv-codec-headers' commits and sums are those of the Linux script,
# `installer/linux/ffmpeg.sh`, and are read from it. `source` has it as
# `linux-ffmpeg.sh`.
set -euo pipefail

# The image of the command above. It is that of the Linux build.
IMAGE=debian@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c

# Intel's dispatcher for Quick Sync, which `hevc_qsv` calls. It finds the decoder of
# the PC's own Intel driver. The commit is that of the tag.
VPL_VERSION=2.18.0
VPL_COMMIT=614c133fb0996eb3058af8ad297cbe7c8db01b31
VPL_URL=https://github.com/intel/libvpl/archive/refs/tags/v$VPL_VERSION.tar.gz
VPL_SHA256=94c7cec85c81564f5d3c2f0226dfd74c72cdcc35ab881a4b143d27ec6c2028be
VPL_ARCHIVE=libvpl-$VPL_VERSION.tar.gz

# The names that Farpane loads (crates/farpane-media/src/ffmpeg.rs).
LIBRARIES="avutil-61.dll swresample-7.dll avcodec-63.dll"
# What they may ask for: Windows' own DLLs, and each other.
ALLOWED="advapi32.dll bcrypt.dll kernel32.dll msvcrt.dll ole32.dll avutil-61.dll"

JOBS=${JOBS:-$(($(nproc) / 2))}
[ "$JOBS" -ge 1 ] || JOBS=1
here=$(cd "$(dirname "$0")" && pwd)
build=/build
host=x86_64-w64-mingw32

fail() {
    echo "ffmpeg.sh: $*" >&2
    exit 1
}

pins=$here/linux-ffmpeg.sh
[ -f "$pins" ] || pins=$here/../linux/ffmpeg.sh
[ -f "$pins" ] || fail "the Linux ffmpeg.sh, which has the pins, is not there"
eval "$(grep -E '^(FFMPEG|NV)_(COMMIT|URL|SHA256|ARCHIVE|TAG)=' "$pins")"
: "${FFMPEG_COMMIT:?}" "${FFMPEG_URL:?}" "${FFMPEG_SHA256:?}" "${FFMPEG_ARCHIVE:?}"
: "${NV_TAG:?}" "${NV_COMMIT:?}" "${NV_URL:?}" "${NV_SHA256:?}" "${NV_ARCHIVE:?}"

export DEBIAN_FRONTEND=noninteractive
# The linker and strip write this into each DLL in place of the time, so that the
# same build gives the same files.
export SOURCE_DATE_EPOCH=0
apt-get update -q
apt-get install -qy --no-install-recommends \
    build-essential nasm pkg-config cmake curl ca-certificates \
    gcc-mingw-w64-x86-64-win32 g++-mingw-w64-x86-64-win32 mingw-w64-x86-64-dev

mkdir -p "$build/download" "$build/ffmpeg" "$build/nv" "$build/vpl"

# An archive beside this script is used as it is. Either way its sum is checked.
fetch() {
    local archive=$1 url=$2 sum=$3
    if [ -f "$here/$archive" ]; then
        cp "$here/$archive" "$build/download/$archive"
    else
        curl -sSfL --retry 3 -o "$build/download/$archive" "$url"
    fi
    echo "$sum  $build/download/$archive" | sha256sum -c - || fail "$archive is not the expected one"
}
fetch "$FFMPEG_ARCHIVE" "$FFMPEG_URL" "$FFMPEG_SHA256"
fetch "$NV_ARCHIVE" "$NV_URL" "$NV_SHA256"
fetch "$VPL_ARCHIVE" "$VPL_URL" "$VPL_SHA256"
tar -xzf "$build/download/$FFMPEG_ARCHIVE" -C "$build/ffmpeg" --strip-components=1
tar -xzf "$build/download/$NV_ARCHIVE" -C "$build/nv" --strip-components=1
tar -xzf "$build/download/$VPL_ARCHIVE" -C "$build/vpl" --strip-components=1

make -C "$build/nv" install PREFIX="$build/prefix"

cmake -S "$build/vpl" -B "$build/vpl-build" \
    -DCMAKE_SYSTEM_NAME=Windows -DCMAKE_SYSTEM_PROCESSOR=x86_64 \
    -DCMAKE_C_COMPILER=$host-gcc -DCMAKE_CXX_COMPILER=$host-g++ \
    -DCMAKE_RC_COMPILER=$host-windres -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="$build/prefix" -DBUILD_SHARED_LIBS=OFF \
    -DBUILD_TESTS=OFF -DBUILD_EXAMPLES=OFF -DINSTALL_EXAMPLE_CODE=OFF
cmake --build "$build/vpl-build" -j"$JOBS"
cmake --install "$build/vpl-build"

# Only what was installed above is found.
export PKG_CONFIG_LIBDIR=$build/prefix/lib/pkgconfig

# Nothing is taken that is not named here. The app decodes HEVC (in software, over
# Direct3D 11, on NVIDIA and with Intel's Quick Sync) and the Mac's AAC sound, and
# nothing else. `hevc_d3d11va`, which the app does not use, is there because FFmpeg
# does not link `hevc_d3d11va2` without it. swresample is built because the app
# loads it. Threads are Windows' own, so that there is no winpthreads. `-static`
# puts the compiler's runtime libraries into the DLLs. No GPL, no nonfree, no
# version 3.
configure_options=(
    --prefix="$build/install"
    --arch=x86_64
    --target-os=mingw32
    --cross-prefix=$host-
    --pkg-config=pkg-config
    --pkg-config-flags=--static
    --extra-ldflags=-static
    --extra-libs=-lstdc++
    --enable-shared
    --disable-static
    --disable-autodetect
    --disable-everything
    --disable-programs
    --disable-doc
    --disable-debug
    --disable-network
    --disable-avformat
    --disable-avfilter
    --disable-avdevice
    --disable-swscale
    --enable-w32threads
    --enable-d3d11va
    --enable-ffnvcodec
    --enable-cuvid
    --enable-libvpl
    --enable-decoder=hevc
    --enable-decoder=hevc_cuvid
    --enable-decoder=hevc_qsv
    --enable-decoder=aac
    --enable-hwaccel=hevc_d3d11va2
    --enable-hwaccel=hevc_d3d11va
)
cd "$build/ffmpeg"
./configure "${configure_options[@]}" | tee "$build/configure.txt"

# Configure drops a part whose needs are not met without saying so.
expect() {
    grep -qx "#define $1 $2" config.h config_components.h || fail "configure did not set $1 to $2"
}
expect HAVE_W32THREADS 1
expect HAVE_PTHREADS 0
expect CONFIG_GPL 0
expect CONFIG_NONFREE 0
expect CONFIG_VERSION3 0
expect CONFIG_SWRESAMPLE 1
expect CONFIG_D3D11VA 1
expect CONFIG_CUDA 1
expect CONFIG_CUVID 1
expect CONFIG_QSVDEC 1
expect CONFIG_HEVC_DECODER 1
expect CONFIG_HEVC_CUVID_DECODER 1
expect CONFIG_HEVC_QSV_DECODER 1
expect CONFIG_AAC_DECODER 1
expect CONFIG_HEVC_D3D11VA_HWACCEL 1
expect CONFIG_HEVC_D3D11VA2_HWACCEL 1
expect CONFIG_HEVC_MP4TOANNEXB_BSF 1
# And nothing has brought more with it.
only() {
    local found
    found=$(grep -c "^#define CONFIG_[A-Z0-9_]*_$1 1\$" config_components.h || true)
    [ "$found" = "$2" ] || fail "configure enabled $found of $1 and not $2"
}
only DECODER 4
only ENCODER 0
only HWACCEL 2
only PARSER 0
only BSF 1
license=$(sed -n 's/^License: //p' "$build/configure.txt")
[ "$license" = "LGPL version 2.1 or later" ] || fail "the license is '$license', not LGPL 2.1"

make -j"$JOBS"
make install

rm -rf /out/ffmpeg /out/source /out/BUILD.txt
mkdir -p /out/ffmpeg /out/source
for library in $LIBRARIES; do
    [ -e "$build/install/bin/$library" ] || fail "$library was not built"
    cp "$build/install/bin/$library" "/out/ffmpeg/$library"
    headers=$($host-objdump -p "/out/ffmpeg/$library")
    for needed in $(sed -n 's/^\s*DLL Name: //p' <<<"$headers" | tr 'A-Z' 'a-z'); do
        [[ " $ALLOWED " == *" $needed "* ]] || fail "$library needs $needed"
    done
    # Addresses that change from run to run, and data that cannot run.
    for flag in HIGH_ENTROPY_VA DYNAMIC_BASE NX_COMPAT; do
        grep -q "$flag" <<<"$headers" || fail "$library lacks $flag"
    done
done

cp COPYING.LGPLv2.1 /out/ffmpeg/
# The headers are compiled in, and their license asks for its notice to go along.
sed -n '1,/\*\//p' "$build/nv/include/ffnvcodec/dynlink_loader.h" \
    >/out/ffmpeg/nv-codec-headers-LICENSE.txt
cp "$build/vpl/LICENSE" /out/ffmpeg/libvpl-LICENSE.txt
# Parts of the compiler's runtime libraries (libgcc and libstdc++) and of
# MinGW-w64's are in the DLLs. These have their notices, as Debian ships them.
cp /usr/share/doc/gcc-mingw-w64-x86-64-win32/copyright /out/ffmpeg/gcc-runtime-COPYRIGHT.txt
cp /usr/share/doc/mingw-w64-x86-64-dev/copyright /out/ffmpeg/mingw-w64-runtime-COPYRIGHT.txt
# As the library itself records it.
configuration=$(grep -aom1 -- '--prefix=[[:print:]]*' /out/ffmpeg/avutil-61.dll)
echo "$configuration" >/out/ffmpeg/CONFIGURATION.txt
! grep -aE -- '--enable-(gpl|nonfree)' /out/ffmpeg/*.dll || fail "a library says it is GPL or nonfree"

cp "$build/download/$FFMPEG_ARCHIVE" "$build/download/$NV_ARCHIVE" "$build/download/$VPL_ARCHIVE" \
    /out/source/
cp "$here/ffmpeg.sh" /out/source/ffmpeg.sh
cp "$pins" /out/source/linux-ffmpeg.sh
cat >/out/source/SOURCES.txt <<EOF
The source of the FFmpeg libraries that come with Farpane for Windows.

$FFMPEG_ARCHIVE
  FFmpeg 9.1, unchanged. License: $license
  Commit: $FFMPEG_COMMIT
  From: $FFMPEG_URL

$NV_ARCHIVE
  NVIDIA's codec headers, unchanged. License: MIT
  Tag: $NV_TAG, commit $NV_COMMIT
  From: $NV_URL

$VPL_ARCHIVE
  Intel's Video Processing Library, unchanged, linked into the libraries.
  License: MIT
  Version: $VPL_VERSION, commit $VPL_COMMIT
  From: $VPL_URL

ffmpeg.sh, linux-ffmpeg.sh
  ffmpeg.sh builds the DLLs. The command at its top does it, with this folder
  mounted as /script. It reads the first two commits from linux-ffmpeg.sh.

Parts of the compiler's runtime libraries (libgcc and libstdc++, GPL 3 with the
GCC Runtime Library Exception) and of the MinGW-w64 runtime are linked into the
DLLs too. Their source is not in here. They are these packages of Debian 13:
$(dpkg-query -W -f='  ${Package} ${Version}, from the source package ${source:Package} ${source:Version}\n' \
    gcc-mingw-w64-x86-64-win32-runtime mingw-w64-x86-64-dev)
The GCC that the first is made from is Debian's source package gcc-14
$(dpkg-query -W -f='${Version}' gcc-mingw-w64-x86-64-win32-runtime | sed 's/+.*//').

Container image: $IMAGE

Configured with:
  ./configure$(printf ' %q' "${configure_options[@]}")
with PKG_CONFIG_LIBDIR naming the installed nv-codec-headers and libvpl.

SHA-256 of the archives beside this file, and of the DLLs built from them:
$(cd /out/source && sha256sum "$FFMPEG_ARCHIVE" "$NV_ARCHIVE" "$VPL_ARCHIVE")
$(cd /out/ffmpeg && sha256sum $LIBRARIES)
EOF

{
    echo "Image: $IMAGE"
    echo "gcc: $($host-gcc -dumpfullversion)"
    echo "nasm: $(nasm -v)"
    # The image's digest does not fix what apt installs on top of it.
    dpkg-query -W -f='${Package}: ${Version}\n' \
        gcc-mingw-w64-x86-64-win32 g++-mingw-w64-x86-64-win32 gcc-mingw-w64-x86-64-win32-runtime \
        binutils-mingw-w64-x86-64 mingw-w64-x86-64-dev nasm cmake pkg-config
} >/out/BUILD.txt

echo "ffmpeg.sh: done. License: $license"
for library in $LIBRARIES; do
    echo "  $library: $(stat -c %s "/out/ffmpeg/$library") bytes"
done
