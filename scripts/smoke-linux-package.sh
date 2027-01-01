#!/usr/bin/env bash
# Smoke test for an installed ApexShot package: the binary starts, short screen
# recordings through the real recorder produce playable MP4s, and the editors,
# Settings and History open. Needs Xvfb, xvfb-run, dbus-run-session, ffmpeg and
# ffprobe; running as root is fine.
#
# Two recordings, both stopped with `apexshot record stop`: one through
# --overlay-stop, the path the app's own controls take, and one bare
# `record screen`, the path with no controls. Each runs under a hard timeout so
# a recorder that never stops fails the job instead of hanging it.
set -euo pipefail
out_dir=${1:-/tmp}

apexshot --version

# The recorder needs an X display; Xvfb stands in for a desktop session.
unset WAYLAND_DISPLAY

# A recording of Xvfb's blank screen compresses to a few kilobytes with some
# encoders, so its size says nothing. Decode it and count the frames instead.
check_recording() {
    local name=$1 out=$2
    if [[ ! -s $out ]]; then
        echo "::error::$name recording is missing or empty: $out" >&2
        return 1
    fi
    local errors
    if ! errors=$(ffmpeg -nostdin -v error -xerror -i "$out" -f null - 2>&1) || [[ -n $errors ]]; then
        echo "::error::$name recording does not decode cleanly: $out" >&2
        echo "$errors" >&2
        return 1
    fi
    local frames duration
    frames=$(ffprobe -v error -count_frames -select_streams v:0 \
        -show_entries stream=nb_read_frames -of csv=p=0 "$out")
    frames=${frames%%[!0-9]*}
    duration=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$out")
    echo "recorded $(stat -c %s "$out") bytes, $frames frames, ${duration}s ($name)"
    # Several seconds are recorded, so a working recorder is well past one.
    if ! awk -v f="$frames" -v d="$duration" 'BEGIN { exit !(f >= 30 && d >= 1.0) }'; then
        echo "::error::$name recording is shorter than one second ($frames frames, ${duration}s)" >&2
        return 1
    fi
}

record_and_check() {
    local name=$1
    shift
    local out=$out_dir/apexshot-smoke-$name.mp4
    local log
    log=$(mktemp)
    rm -f "$out"

    local status=0
    timeout --kill-after=10 180 \
        xvfb-run -a -s "-screen 0 1280x720x24" dbus-run-session -- bash -c '
        set -uo pipefail
        out=$1
        log=$2
        shift 2
        apexshot record screen "$@" --output "$out" > "$log" 2>&1 &
        recorder=$!
        # Startup plus any countdown, then a few seconds of recording.
        sleep 10
        stopped=0
        for _ in $(seq 30); do
            if apexshot record stop; then stopped=1; break; fi
            kill -0 "$recorder" 2>/dev/null || break
            sleep 1
        done
        if (( ! stopped )); then
            echo "::error::the recording could not be stopped through its control" >&2
            kill -TERM "$recorder" 2>/dev/null
            exit 1
        fi
        for _ in $(seq 60); do
            kill -0 "$recorder" 2>/dev/null || break
            sleep 1
        done
        wait "$recorder"
    ' _ "$out" "$log" "$@" || status=$?

    echo "--- $name recorder output ---"
    cat "$log"
    if (( status != 0 )); then
        echo "::error::the $name smoke recording failed (exit $status)" >&2
        return 1
    fi

    check_recording "$name" "$out"
}

record_and_check controls --overlay-stop
record_and_check standalone

# Each window must open and stay open. A package missing a library the windows
# load at run time fails here and nowhere earlier. One X server serves them all,
# started here and waited for: not every distribution's xvfb-run waits for its
# server before running the command.
x_number=$(mktemp)
x_log=$(mktemp)
# -noreset: otherwise the server resets each time a window's process ends.
Xvfb -displayfd 3 -noreset -screen 0 1280x800x24 -nolisten tcp 3>"$x_number" >"$x_log" 2>&1 &
x_server=$!
trap 'kill "$x_server" 2>/dev/null || true' EXIT
for _ in $(seq 150); do
    [[ -s $x_number ]] && break
    kill -0 "$x_server" 2>/dev/null || break
    sleep 0.2
done
if [[ ! -s $x_number ]]; then
    echo "::error::the X server for the window checks did not start" >&2
    cat "$x_log" >&2
    exit 1
fi
x_display=:$(<"$x_number")

open_and_check() {
    local name=$1
    shift
    local log status=0
    log=$(mktemp)
    DISPLAY=$x_display timeout --kill-after=10 30 \
        dbus-run-session -- "$@" > "$log" 2>&1 || status=$?
    echo "--- $name window output ---"
    cat "$log"
    # 124 and 137: the window was still open when the time ran out.
    if (( status != 124 && status != 137 )); then
        echo "::error::the $name window did not stay open (exit $status)" >&2
        return 1
    fi
}

picture=$out_dir/apexshot-smoke.png
ffmpeg -nostdin -v error -y -f lavfi -i testsrc2=size=640x480 -frames:v 1 "$picture"
open_and_check "image editor" apexshot edit "$picture"
open_and_check "video editor" apexshot video-editor "$out_dir/apexshot-smoke-standalone.mp4"
open_and_check settings apexshot settings
open_and_check history apexshot history
