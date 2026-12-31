#!/usr/bin/env bash
# Installs Farpane's .deb, .rpm and .flatpak, each on a bare system, and tries what was
# installed:
#
#   try-packages.sh <folder with the packages> <fake-mac built for Linux>
#
# It starts a container for each system, which runs this script again as `inside`.
set -euo pipefail

if [ "$1" != inside ]; then
    files=$(cd "$1" && pwd)
    mac=$(cd "$(dirname "$2")" && pwd)/${2##*/}
    here=$(cd "$(dirname "$0")" && pwd)
    video=${here%/installer/linux}/crates/farpane-session/tests/pictures.hevc
    # Docker would mount an empty folder in the place of a file that is not there.
    [ -f "$mac" ] || { echo "try-packages.sh: there is no $mac" >&2; exit 1; }
    for what in deb rpm flatpak; do
        options=() image=debian:13
        case $what in
            rpm) image=fedora:45 ;;
            # It makes a sandbox of its own, which a container does not allow otherwise.
            flatpak) options=(--privileged) ;;
        esac
        docker run --rm "${options[@]}" -v "$files:/files:ro" -v "$here:/try:ro" -v "$mac:/fake-mac:ro" \
            -v "$video:/pictures.hevc:ro" "$image" bash /try/try-packages.sh inside "$what"
    done
    exit 0
fi

system="$(. /etc/os-release && echo "$PRETTY_NAME"), .$2"
flatpak=''
if [ "$2" = flatpak ]; then
    flatpak=dev.wapenshaw.farpane
    # The sandbox has a /tmp of its own. This folder it shares with the system.
    export TMPDIR=$HOME/.var/app/$flatpak/data
    mkdir -p "$TMPDIR"
fi
folder=$(mktemp -d)
app='' mac='' x=''

# One line that says what failed, and then what Farpane had to say.
fail() {
    echo "try-packages.sh: $system: $1" >&2
    tail -n 20 "$folder"/logs/*.log "$folder/output" >&2 2>/dev/null || true
    exit 1
}
# SIGKILL, as a stopped process does not end on any other.
trap 'kill -KILL $app $mac $x 2>/dev/null || true' EXIT

# Waits until a command succeeds: seconds, what is waited for, the command.
wait_for() {
    local deadline=$((SECONDS + $1)) what=$2
    shift 2
    until "$@" >/dev/null 2>&1; do
        [ -z "$app" ] || kill -0 "$app" 2>/dev/null || fail "Farpane ended by itself before $what"
        [ "$SECONDS" -lt "$deadline" ] || fail "no $what in time"
        sleep 0.2
    done
}
logged() { grep -qF -- "$1" "$folder"/logs/*.log; }
in_log() { wait_for 60 "\"$1\" in the log" logged "$1"; }

# Starts the installed Farpane on $folder, with these arguments.
start() {
    farpane --folder "$folder" "$@" >"$folder/output" 2>&1 &
    app=$!
    wait_for 60 "window on the X server" xdotool search --onlyvisible --name Farpane
}
# It has to be there still, as it may not end by itself before this.
stop() {
    kill -0 "$app" 2>/dev/null || fail "Farpane ended by itself"
    if [ -n "$flatpak" ]; then flatpak kill "$flatpak"; else kill -KILL "$app"; fi
    wait "$app" 2>/dev/null || true
    app=''
}

# The package first and alone, so that one which asks for too little fails below.
if [ -n "$flatpak" ]; then
    apt-get update -q || fail "apt-get update failed"
    apt-get install -qy flatpak dbus xvfb xdotool || fail "Flatpak did not install"
    # The file says itself where its runtime is.
    flatpak install -y --noninteractive /files/Farpane-*.flatpak || fail "the .flatpak did not install"
    export XDG_RUNTIME_DIR=/run/user/0
    mkdir -p -m 700 "$XDG_RUNTIME_DIR"
    DBUS_SESSION_BUS_ADDRESS=$(dbus-daemon --session --fork --print-address)
    export DBUS_SESSION_BUS_ADDRESS
    printf '#!/bin/sh\nexec flatpak run --env=FARPANE_ONLY_HERE=1 %s "$@"\n' "$flatpak" >/usr/bin/farpane
    chmod 755 /usr/bin/farpane
elif command -v apt-get >/dev/null; then
    apt-get update -q || fail "apt-get update failed"
    apt-get install -qy /files/Farpane-*.deb || fail "the .deb did not install"
    apt-get install -qy xvfb xdotool || fail "the test's own tools did not install"
else
    dnf install -qy /files/Farpane-*.rpm || fail "the .rpm did not install"
    dnf install -qy xorg-x11-server-Xvfb xdotool || fail "the test's own tools did not install"
fi

# By their names, as a pattern that finds no file checks nothing.
home=/usr/lib/farpane inside=()
if [ -n "$flatpak" ]; then
    home=/app/lib/farpane
    inside=(flatpak run --command=env "$flatpak")
fi
program=$home/farpane
libraries=()
for name in libavcodec.so.63 libavutil.so.61 libswresample.so.7; do
    file=$home/ffmpeg/$name
    "${inside[@]}" test -f "$file" || fail "$name is missing"
    "${inside[@]}" test -s "$file" || fail "$name is empty"
    libraries+=("$file")
done
for file in "$program" "${libraries[@]}"; do
    # On its own line, so that a failure of ldd is not lost in a pipe.
    linked=$("${inside[@]}" ldd "$file" 2>&1) || fail "ldd failed for $file: $linked"
    missing=$(grep "not found" <<<"$linked" | sort -u || true)
    [ -z "$missing" ] || fail "$file lacks a library: $(echo $missing)"
done

# Only this computer, and a folder of its own: never anybody's real settings.
export FARPANE_ONLY_HERE=1 DISPLAY=:7
Xvfb :7 -screen 0 1280x860x24 >/tmp/xvfb.log 2>&1 &
x=$!
wait_for 30 "X server" xdotool getmouselocation

start
in_log "loaded FFmpeg"
# The system may have an FFmpeg of its own under the same names.
process=$app
[ -z "$flatpak" ] || process=$(grep -lx farpane /proc/[0-9]*/comm | grep -o '[0-9]*' | head -n 1)
codec=$(awk '/libavcodec/ { print $6 }' "/proc/$process/maps" | sort -u)
[[ $codec = *$home/ffmpeg/libavcodec.so.63 ]] ||
    fail "Farpane did not load its own libavcodec, but: ${codec:-none}"

# A later Farpane hands its command line to the first and ends. It also ends with 0 after
# 5 seconds without an answer, so the first one has to log that it took it, which it does
# on the thread that draws.
timeout 30 farpane --folder "$folder" >/dev/null 2>&1 ||
    fail "a second start did not end with success"
logged "another Farpane was started" || fail "Farpane is open but does not answer"
stop

# A session with the scripted Mac: the picture setting, the address, and fake-mac's arguments.
# The password is typed and the rest is done by keyboard, so no pixel position is needed.
session() {
    local picture=$1 address=$2
    shift 2
    folder=$(mktemp -d)
    cat >"$folder/macs.json" <<EOF
{"version": 1, "soundOn": true, "macs": [{"id": "try-a", "name": "try-a",
 "address": "$address", "user": "alex", "remember": false, "picture": "$picture",
 "auto": false, "sound": true}]}
EOF
    /fake-mac --rate 30 "$@" >"$folder/mac" 2>&1 &
    mac=$!
    wait_for 30 "scripted Mac" grep -q "correct horse" "$folder/mac"
    start --connect try-a
    # The password field has the focus once the window is drawn, which no log line says.
    in_log "farpane::frame: window:"
    sleep 3
    xdotool type --delay 100 "correct horse"
    xdotool key Return
    # Return has the Mac say which screens it has, and puts the focus on "All settings".
    in_log "session 1 closed"
    sleep 3
    # Back over "View only", "Full screen" and "Quality" to "Connect".
    for key in shift+Tab shift+Tab shift+Tab shift+Tab Return; do
        xdotool key "$key"
        sleep 0.5
    done
    in_log "opened at (1920, 1080), control true"
}

session standard 127.0.0.1:5999
stop
kill "$mac" || fail "the scripted Mac ended by itself"
session high 127.0.0.2:5999 --video /pictures.hevc
in_log "the video is decoded by"
in_log "video decoded in"
stop

echo "try-packages.sh: $system: installed, FFmpeg is there, it answers, and both sessions open"
