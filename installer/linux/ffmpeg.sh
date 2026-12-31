#!/usr/bin/env bash
# Builds the FFmpeg that goes into Farpane's AppImage, inside a Debian 13
# container. It writes to /out:
#
#   ffmpeg/     the three libraries, their licenses and how they were configured
#   source/     everything needed to build the same libraries again
#   BUILD.txt   the tools that built them
#
# From the root of the repository, in PowerShell (JOBS should match --cpus):
#
#   docker run --rm --cpus 4 -e JOBS=4 -v "${PWD}/installer/linux:/script:ro" -v "${PWD}/target/linux-ffmpeg:/out" debian@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c bash /script/ffmpeg.sh
#
# The same works from a copy of the `source` folder, mounted as /script. The
# archives there are then used instead of downloading them.
#
# The build happens in the container's own file system, which is much faster
# than a folder of the host, and is gone with the container.
set -euo pipefail

# The image of the command above: Debian 13, whose glibc, 2.41, is the oldest
# among the systems that Farpane for Linux supports (Debian 13, Ubuntu 26.04 and
# newer, and what is made from those, and Fedora 45). A library needs at least
# the glibc versions of the functions that it was linked against, so it is built
# with the oldest. BUILD.txt records what these need in the end.
IMAGE=debian@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c

# The same commit as the Windows release, which is FFmpeg 9.1.
FFMPEG_COMMIT=e31618adba855f74c5b838f156cfddf3b76d10f9
FFMPEG_URL=https://github.com/FFmpeg/FFmpeg/archive/$FFMPEG_COMMIT.tar.gz
# GitHub makes these archives when asked for. If it ever packs them another way,
# this sum stops matching although the source is the same.
FFMPEG_SHA256=4f22b7fbfa929b90af83c6fb68dd9951477ce5873bfe24acf14104f6665cc79d
FFMPEG_ARCHIVE=FFmpeg-$FFMPEG_COMMIT.tar.gz

# NVIDIA's headers. This tag asks for Linux driver 570.0 or newer. The next one,
# n13.1.15.0, asks for 610.0, which many PCs do not have yet.
NV_TAG=n13.0.19.1
NV_COMMIT=88fee5c37318c991a8762d423530f91681e32e3a
NV_URL=https://github.com/FFmpeg/nv-codec-headers/archive/$NV_COMMIT.tar.gz
NV_SHA256=a5f838f82e6208505102c2ce257673288846b18092f1f66368340b1338cd93f4
NV_ARCHIVE=nv-codec-headers-$NV_TAG.tar.gz

# The names that Farpane loads (crates/farpane-media/src/ffmpeg.rs).
LIBRARIES="libavutil.so.61 libswresample.so.7 libavcodec.so.63"

JOBS=${JOBS:-$(($(nproc) / 2))}
[ "$JOBS" -ge 1 ] || JOBS=1
here=$(cd "$(dirname "$0")" && pwd)
build=/build

fail() {
    echo "ffmpeg.sh: $*" >&2
    exit 1
}

export DEBIAN_FRONTEND=noninteractive
apt-get update -q
apt-get install -qy --no-install-recommends \
    build-essential nasm pkg-config libva-dev patchelf curl ca-certificates

mkdir -p "$build/download" "$build/ffmpeg" "$build/nv"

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
tar -xzf "$build/download/$FFMPEG_ARCHIVE" -C "$build/ffmpeg" --strip-components=1
tar -xzf "$build/download/$NV_ARCHIVE" -C "$build/nv" --strip-components=1

make -C "$build/nv" install PREFIX="$build/nv-install"
export PKG_CONFIG_PATH=$build/nv-install/lib/pkgconfig

# Nothing is taken just because the container happens to have it: only what is
# named here gets in, so there is no X11, and libva stays the system's own.
# Pthreads have to be named as well, or software decoding would use one thread.
# The app decodes HEVC (in software, on NVIDIA and over VA-API) and the Mac's
# AAC sound, and nothing else. No GPL, no nonfree, no version 3.
configure_options=(
    --prefix="$build/install"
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
    --disable-xlib
    --disable-vdpau
    --disable-libdrm
    --enable-pthreads
    --enable-ffnvcodec
    --enable-cuvid
    --enable-nvdec
    --enable-vaapi
    --enable-decoder=hevc
    --enable-decoder=hevc_cuvid
    --enable-decoder=aac
    --enable-hwaccel=hevc_nvdec
    --enable-hwaccel=hevc_vaapi
)
cd "$build/ffmpeg"
./configure "${configure_options[@]}" | tee "$build/configure.txt"

# Configure drops a part whose needs are not met without saying so.
expect() {
    grep -qx "#define $1 $2" config.h config_components.h || fail "configure did not set $1 to $2"
}
expect HAVE_VAAPI_DRM 1
expect HAVE_VAAPI_X11 0
expect HAVE_PTHREADS 1
expect CONFIG_LIBDRM 0
expect CONFIG_GPL 0
expect CONFIG_NONFREE 0
expect CONFIG_VERSION3 0
expect CONFIG_HEVC_DECODER 1
expect CONFIG_HEVC_CUVID_DECODER 1
expect CONFIG_HEVC_NVDEC_HWACCEL 1
expect CONFIG_HEVC_VAAPI_HWACCEL 1
expect CONFIG_HEVC_MP4TOANNEXB_BSF 1
expect CONFIG_AAC_DECODER 1
license=$(sed -n 's/^License: //p' "$build/configure.txt")
[ "$license" = "LGPL version 2.1 or later" ] || fail "the license is '$license', not LGPL 2.1"

make -j"$JOBS"
make install

rm -rf /out/ffmpeg /out/source /out/BUILD.txt
mkdir -p /out/ffmpeg /out/source
for library in $LIBRARIES; do
    [ -e "$build/install/lib/$library" ] || fail "$library was not built"
    # A real file under the name that is loaded, not a chain of links.
    cp -L "$build/install/lib/$library" "/out/ffmpeg/$library"
    # So they find each other in their own folder. libva is not there, and comes
    # from the system.
    patchelf --set-rpath '$ORIGIN' "/out/ffmpeg/$library"
done

cp COPYING.LGPLv2.1 /out/ffmpeg/
# The headers are compiled in, and their license asks for its notice to go along.
sed -n '1,/\*\//p' "$build/nv/include/ffnvcodec/dynlink_loader.h" \
    >/out/ffmpeg/nv-codec-headers-LICENSE.txt
# As the library itself records it.
configuration=$(grep -aom1 -- '--prefix=[[:print:]]*' /out/ffmpeg/libavutil.so.61)
echo "$configuration" >/out/ffmpeg/CONFIGURATION.txt
! grep -aE -- '--enable-(gpl|nonfree)' /out/ffmpeg/lib* || fail "a library says it is GPL or nonfree"

cp "$build/download/$FFMPEG_ARCHIVE" "$build/download/$NV_ARCHIVE" /out/source/
cp "$here/ffmpeg.sh" /out/source/
cat >/out/source/SOURCES.txt <<EOF
The source of the FFmpeg libraries that come with Farpane for Linux.

$FFMPEG_ARCHIVE
  FFmpeg 9.1, unchanged. License: $license
  Commit: $FFMPEG_COMMIT
  From: $FFMPEG_URL
  SHA-256: $FFMPEG_SHA256

$NV_ARCHIVE
  NVIDIA's codec headers, unchanged. License: MIT
  Tag: $NV_TAG, commit $NV_COMMIT
  From: $NV_URL
  SHA-256: $NV_SHA256

ffmpeg.sh
  Builds the libraries. The command at its top does it, with this folder
  mounted as /script.

Container image: $IMAGE

Configured with:
  ./configure $(printf '%s ' "${configure_options[@]}")
with PKG_CONFIG_PATH naming the installed nv-codec-headers. After installing,
each library's RUNPATH was set to \$ORIGIN with patchelf.
EOF

{
    echo "Image: $IMAGE"
    echo "gcc: $(gcc -dumpfullversion)"
    echo "nasm: $(nasm -v)"
    echo "glibc: $(getconf GNU_LIBC_VERSION)"
    echo "Highest glibc version that the libraries need: $(readelf -VW /out/ffmpeg/lib* |
        grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1)"
    # The image's digest does not fix what apt installs on top of it.
    dpkg-query -W -f='${Package}: ${Version}\n' \
        gcc-14 binutils nasm libc6-dev libva-dev libva2 libva-drm2 patchelf pkg-config
} >/out/BUILD.txt

echo "ffmpeg.sh: done. License: $license"
