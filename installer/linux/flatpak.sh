#!/usr/bin/env bash
# Makes Farpane's .flatpak out of its .deb, so that it has the same program and FFmpeg as the
# other Linux files. `build.sh` starts it, in its container, after `packages.sh`:
#
#   flatpak.sh <version> <folder with the .deb, and for the .flatpak>
#
# What else Farpane needs is in the runtime, which Flatpak fetches from Flathub as the file
# is installed: the desktop's libraries, libva, fonts and the drivers of the graphics card.
# `try-packages.sh` tries the result.
set -euo pipefail

# Its settings are in ~/.var/app/<this name>, so it stays the same for good.
ID=dev.wapenshaw.farpane
RUNTIME=26.08

fail() {
    echo "flatpak.sh: $*" >&2
    exit 1
}

[ $# -eq 2 ] || fail "needs a version, and the folder with the .deb"
version=$1 out=$2
[ -n "${SOURCE_DATE_EPOCH:-}" ] || fail "SOURCE_DATE_EPOCH is not set"
here=$(cd "$(dirname "$0")" && pwd)

work=$(mktemp -d)
app=$work/app
mkdir -p "$app/var"
dpkg-deb -x "$out/Farpane-$version-amd64.deb" "$work/deb"
mv "$work/deb/usr" "$app/files"

# The desktop sees only files that have the app's name.
share=$app/files/share
desktop=$share/applications/$ID.desktop
mv "$share/applications/farpane.desktop" "$desktop"
sed -i -e "s/^Icon=.*/Icon=$ID/" -e "s/^StartupWMClass=.*/StartupWMClass=$ID/" "$desktop"
desktop-file-validate "$desktop"
mv "$share/icons/hicolor/scalable/apps/farpane.svg" "$share/icons/hicolor/scalable/apps/$ID.svg"
mv "$share/icons/hicolor/256x256/apps/farpane.png" "$share/icons/hicolor/256x256/apps/$ID.png"

mkdir -p "$share/metainfo"
metainfo=$share/metainfo/$ID.metainfo.xml
sed -e "s/@VERSION@/$version/" -e "s/@DATE@/$(date -u -d "@$SOURCE_DATE_EPOCH" +%F)/" \
    "$here/farpane.metainfo.xml" >"$metainfo"
appstreamcli validate --no-net "$metainfo"
# Software centers read this form of it, which has the icon too. Flatpak wants it in this place.
info=$share/app-info
appstreamcli compose --prefix=/ --origin="$ID" --components="$ID" \
    --result-root="$app/files" --data-dir="$info/xmls" --icons-dir="$info/icons/flatpak" "$app/files"
[ -s "$info/xmls/$ID.xml.gz" ] || fail "there is no description for software centers"

cat >"$app/metadata" <<EOF
[Application]
name=$ID
runtime=org.freedesktop.Platform/x86_64/$RUNTIME
sdk=org.freedesktop.Sdk/x86_64/$RUNTIME
EOF

# What Farpane may do outside its sandbox.
permissions=(
    # The Mac, and the windows. X11 only where there is no Wayland.
    --share=network --share=ipc --socket=wayland --socket=fallback-x11
    # The graphics card, and sound.
    --device=dri --socket=pulseaudio
    # Saved passwords, no screen saver while connected, messages, and Macs on the network.
    --talk-name=org.freedesktop.secrets
    --talk-name=org.freedesktop.ScreenSaver
    --talk-name=org.freedesktop.Notifications
    --system-talk-name=org.freedesktop.Avahi
    # Files from the Mac, and screenshots.
    --filesystem=xdg-download --filesystem=xdg-pictures
    # Files that are dragged onto the Mac. GPUI is told only where they are, so without
    # this Farpane could not read them.
    --filesystem=home:ro --filesystem=/media:ro --filesystem=/run/media:ro
)
flatpak build-finish "$app" --command=farpane "${permissions[@]}"

# That of the commit in the repository, so that the same files give the same one here.
time=$(date -u -d "@$SOURCE_DATE_EPOCH" +%Y-%m-%dT%H:%M:%SZ)
# Its check of the icon needs no sandbox of its own, which a container does not allow.
flatpak build-export --disable-sandbox --timestamp="$time" "$work/repository" "$app" stable
name=Farpane-$version-x86_64.flatpak
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
    "$work/repository" "$work/$name" "$ID" stable
mv "$work/$name" "$out/$name"
echo "flatpak.sh: $name, $(stat -c %s "$out/$name") bytes"
