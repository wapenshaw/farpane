#!/usr/bin/env bash
# Makes Farpane's .deb and .rpm. `build.sh` starts it, in its container, once the
# AppImage's folder is complete, so all three have the same program and FFmpeg:
#
#   packages.sh <version> <program> <the AppImage's folder> <folder for the packages>
#
# In both packages:
#
#   /usr/lib/farpane/farpane       the program
#   /usr/lib/farpane/ffmpeg/       FFmpeg's libraries, which it looks for beside itself
#   /usr/bin/farpane               a link to it
#   /usr/share/doc/farpane/        notices, licenses and FFmpeg's source
#
# What the AppImage has for a system without libxkbcommon-x11, and its runtime, are not
# in them: a package can ask for what it needs.
set -euo pipefail

fail() {
    echo "packages.sh: $*" >&2
    exit 1
}

[ $# -eq 4 ] || fail "needs a version, the program, the AppImage's folder and the folder for the packages"
version=$1 program=$2 app=$3 out=$4
# Three numbers, as a hyphen or a letter means something else to dpkg and rpm.
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "$version is not a version of three numbers"
[ -n "${SOURCE_DATE_EPOCH:-}" ] || fail "SOURCE_DATE_EPOCH is not set"

summary="Control a Mac through its own Screen Sharing"
homepage=https://farpane.wapenshaw.dev
maintainer="wapenshaw <wapenshaw@users.noreply.github.com>"
description=(
    "Farpane shows a Mac's screen and controls it, through the Screen Sharing that"
    "every Mac has. Nothing is installed on the Mac."
)

work=$(mktemp -d)
root=$work/root
lib=$root/usr/lib/farpane
doc=$root/usr/share/doc/farpane

mkdir -p "$lib/ffmpeg" "$root/usr/bin"
install -m 755 "$program" "$lib/farpane"
strip --strip-unneeded "$lib/farpane"
ln -s ../lib/farpane/farpane "$root/usr/bin/farpane"
install -m 644 "$app"/usr/bin/ffmpeg/* "$lib/ffmpeg/"
cp -r "$app/usr/share" "$root/usr/"
# Of what only the AppImage has.
rm -r "$doc/licenses/runtime" "$doc/source/runtime"
rm "$doc/licenses/libxkbcommon-COPYING.txt" "$doc/licenses/libxcb-COPYING.txt"
cat >"$doc/copyright" <<EOF
Farpane, $homepage

Farpane's own code is under the MIT license, whose text is in LICENSE in this folder.
What else is in this package, and under which licenses, is here too:
THIRD_PARTY_NOTICES.md, NOTICES-LINUX.md and licenses/. FFmpeg's libraries are under
the GNU Lesser General Public License 2.1 or later, whose text is
/usr/lib/farpane/ffmpeg/COPYING.LGPLv2.1. Their source is in source/.
EOF
find "$root" -type d -exec chmod 755 {} +
find "$root" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +

# --- the .deb ---

# What the program and FFmpeg's libraries are linked to, with the oldest version that
# has all they use. It wants to be where a source package is, and to be told that
# FFmpeg's libraries need each other from this package.
mkdir -p "$work/deb/debian" "$root/DEBIAN"
printf 'Source: farpane\n\nPackage: farpane\nArchitecture: amd64\n' >"$work/deb/debian/control"
for library in "$lib"/ffmpeg/*.so.*; do
    name=${library##*/}
    echo "${name%.so.*} ${name##*.so.} farpane"
done >"$work/deb/debian/shlibs.local"
linked=$(cd "$work/deb" && dpkg-shlibdeps -O -xfarpane -l"$lib/ffmpeg" -e"$lib/farpane" \
    $(printf -- '-e%s ' "$lib"/ffmpeg/*.so.*) | sed -n 's/^shlibs:Depends=//p')
[ -n "$linked" ] || fail "dpkg-shlibdeps gave no dependencies"

# What the program opens while it runs is in no list of the linker's. GPUI does not
# start without these two fonts, or others that a desktop may have.
mkdir -p "$work/control"
{
    echo "Package: farpane"
    echo "Version: $version"
    echo "Architecture: amd64"
    echo "Maintainer: $maintainer"
    echo "Installed-Size: $(du -sk --apparent-size "$root/usr" | cut -f1)"
    echo "Depends: $linked, libwayland-client0, libvulkan1, libasound2t64, fonts-dejavu-core, fonts-dejavu-mono"
    echo "Recommends: mesa-vulkan-drivers | vulkan-icd, libwayland-egl1, libegl1, libx11-data, xdg-utils"
    echo "Suggests: avahi-daemon, gnome-keyring | org.freedesktop.secrets"
    echo "Section: net"
    echo "Priority: optional"
    echo "Homepage: $homepage"
    echo "Description: $summary"
    printf ' %s\n' "${description[@]}"
} >"$work/control/control"
(cd "$root" && find usr -type f -print0 | sort -z | xargs -0 md5sum) >"$work/control/md5sums"
chmod 644 "$work/control"/*
cp "$work/control"/* "$root/DEBIAN/"
chmod 755 "$root/DEBIAN"
touch -d "@$SOURCE_DATE_EPOCH" "$root/DEBIAN"/* "$root/DEBIAN"
deb=Farpane-$version-amd64.deb
dpkg-deb --root-owner-group --build "$root" "$out/$deb" >/dev/null
rm -r "$root/DEBIAN"

# --- the .rpm ---

# rpm finds what the files are linked to by itself. Fedora has an FFmpeg with the same
# names, so these copies must neither be offered to other programs nor asked for.
cat >"$work/farpane.spec" <<EOF
%global debug_package %{nil}
%global _build_id_links none
%global __os_install_post %{nil}
%global __provides_exclude_from ^/usr/lib/farpane/.*\$
%global __requires_exclude ^lib(avcodec|avutil|swresample)\\\\.so.*\$
%global _binary_payload w19.zstdio
%global _buildhost farpane
%global use_source_date_epoch_as_buildtime 1

Name: farpane
Version: $version
Release: 1
Summary: $summary
License: MIT AND LGPL-2.1-or-later
URL: $homepage
Requires: libwayland-client.so.0()(64bit)
Requires: libvulkan.so.1()(64bit)
Requires: libasound.so.2()(64bit)
Requires: dejavu-sans-fonts
Requires: dejavu-sans-mono-fonts
Recommends: mesa-vulkan-drivers
Recommends: libwayland-egl.so.1()(64bit)
Recommends: libEGL.so.1()(64bit)
Recommends: libX11-common
Recommends: xdg-utils
Suggests: avahi

%description
$(printf '%s\n' "${description[@]}")

%install
cp -a "$root/." "%{buildroot}/"

%files
%defattr(-,root,root,-)
/usr/bin/farpane
/usr/lib/farpane
/usr/share/applications/farpane.desktop
/usr/share/icons/hicolor/256x256/apps/farpane.png
/usr/share/icons/hicolor/scalable/apps/farpane.svg
%doc /usr/share/doc/farpane
EOF
rpmbuild -bb --quiet --target x86_64 --define "_topdir $work/rpm" "$work/farpane.spec"
rpm=Farpane-$version-x86_64.rpm
cp "$work/rpm/RPMS/x86_64/farpane-$version-1.x86_64.rpm" "$out/$rpm"

# --- what is in them ---

for file in "$deb" "$rpm"; do
    echo "packages.sh: $file, $(stat -c %s "$out/$file") bytes"
done
dpkg-deb --field "$out/$deb" Depends Recommends | sed 's/^/  /'
rpm -qp --requires "$out/$rpm" | grep -v '^rpmlib' | sed 's/^/  /'
! rpm -qp --provides "$out/$rpm" | grep -F '.so' || fail "the .rpm offers its libraries to other programs"
! rpm -qp --requires "$out/$rpm" | grep -E 'avcodec|avutil|swresample' || fail "the .rpm asks for another FFmpeg"
rm -rf "${work:?}"
