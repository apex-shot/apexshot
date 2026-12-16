#!/bin/bash
# shellcheck shell=bash
set -euo pipefail

# ============================================================================
# ApexShot openSUSE Installer
# Installs ApexShot from published GitHub Release RPMs.
# Usage: curl -fsSL https://raw.githubusercontent.com/apex-shot/apexshot/main/scripts/opensuse-install.sh | bash
# ============================================================================

REPO="apex-shot/apexshot"
RELEASES_URL="https://github.com/${REPO}/releases"
VERSION=""
TMPDIR=""
SUDO=""
SCRIPT_NAME="opensuse-install"
TELEMETRY_CHANNEL="install"
TELEMETRY_URL="${APEXSHOT_TELEMETRY_URL:-https://apexshot.org/api/download-telemetry}"
MIRROR_URL="${APEXSHOT_MIRROR_URL-https://dl.apexshot.org}"
INSTALL_ID=""
FORCE_REINSTALL=0
FROM_SOURCE=0
ATTEMPT_ID=""
INSTALL_STARTED=0
INSTALL_COMPLETE=0
INSTALL_PHASE="starting"
LOCK_HOLDER_PID=""

# A fresh UUID for this installer run. It joins the download, install, and
# launch events of one attempt and is never written to disk.
generate_attempt_id() {
    if command -v uuidgen >/dev/null 2>&1; then
        uuidgen
        return
    fi
    if [[ -r /proc/sys/kernel/random/uuid ]]; then
        cat /proc/sys/kernel/random/uuid
        return
    fi
    if [[ -r /dev/urandom ]] && command -v od >/dev/null 2>&1; then
        local hex
        hex=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
        printf '%s-%s-%s-%s-%s\n' \
            "${hex:0:8}" "${hex:8:4}" "${hex:12:4}" "${hex:16:4}" "${hex:20:12}"
        return
    fi
    printf '%08x-%04x-%04x-%04x-%012x\n' "$$" "$RANDOM" "$RANDOM" "$RANDOM" "$((RANDOM * RANDOM))"
}

# --- Concurrent-install guard -------------------------------------------------
#
# One installer at a time per desktop user, shared by every distro script. The
# lock helper runs in the desktop user's context and owns every path operation
# on ~/.apexshot-install, so a sudo/root run never opens, stats, chowns, or
# chmods a path in a user-controlled home. A root-side wrapper only supervises
# that helper and kills it when this installer exits, including SIGKILL. The
# guard path ignores XDG_STATE_HOME so normal and sudo runs of the same user
# share it. Unsafe or unavailable guards fail closed with instructions.
LOCK_DIR=""
LOCK_FILE=""
LOCK_HOLDER_PID=""
LOCK_BASH="/bin/bash"
if [[ ! -x "$LOCK_BASH" ]]; then
    LOCK_BASH="$(command -v bash 2>/dev/null || true)"
fi

install_lock_dir_for() {
    printf '%s/.apexshot-install' "$1"
}

lock_home() {
    local user="${SUDO_USER:-}"
    local home=""
    if [[ $EUID -eq 0 && -n "$user" && "$user" != "root" ]]; then
        home=$(getent passwd "$user" 2>/dev/null | cut -d: -f6 || true)
    fi
    if [[ -z "$home" ]]; then
        home="${HOME:-}"
    fi
    printf '%s' "$home"
}

lock_user() {
    if [[ $EUID -eq 0 && -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
        printf '%s' "${SUDO_USER}"
    else
        printf '%s' "${USER:-}"
    fi
}

lock_guard_failure() {
    err "Cannot start the ApexShot install guard: $1."
    info "Resolve the problem above, then run this installer again."
    exit 1
}

lock_holder_helper() {
    local lock_file=$1
    local lock_dir=${lock_file%/*}
    local fd mode
    if ! command -v flock >/dev/null 2>&1; then
        printf 'unsafe:no-flock\n'
        return 3
    fi
    if [[ -L "$lock_dir" ]]; then
        printf 'unsafe:symlink-dir\n'
        return 3
    fi
    if [[ -e "$lock_dir" && ! -d "$lock_dir" ]]; then
        printf 'unsafe:not-dir\n'
        return 3
    fi
    if [[ ! -d "$lock_dir" ]]; then
        if ! mkdir -m 700 "$lock_dir" 2>/dev/null; then
            printf 'unsafe:create\n'
            return 3
        fi
    fi
    if [[ ! -O "$lock_dir" ]]; then
        printf 'unsafe:owner\n'
        return 3
    fi
    mode=$(stat -c '%a' "$lock_dir" 2>/dev/null || true)
    if [[ "$mode" != "700" ]]; then
        printf 'unsafe:mode\n'
        return 3
    fi
    if [[ -L "$lock_file" ]]; then
        printf 'unsafe:lock-symlink\n'
        return 3
    fi
    if [[ -e "$lock_file" && ! -f "$lock_file" ]]; then
        printf 'unsafe:lock-type\n'
        return 3
    fi
    exec {fd}>>"$lock_file" || { printf 'unsafe:open\n'; return 3; }
    chmod 600 "$lock_file" 2>/dev/null || { printf 'unsafe:lock-mode\n'; return 3; }
    if flock -n "$fd"; then
        printf 'locked\n'
        while read -t 0.2 -r _ || [[ $? -gt 128 ]]; do :; done
        return 0
    fi
    printf 'busy\n'
    return 1
}

lock_holder_message() {
    case "$1" in
        unsafe:no-flock)
            printf 'flock is not installed; install util-linux (or the package that provides flock) and re-run'
            ;;
        unsafe:symlink-dir)
            printf '%s is a symlink; remove it and re-run' "$LOCK_DIR"
            ;;
        unsafe:not-dir)
            printf '%s is not a directory; remove it and re-run' "$LOCK_DIR"
            ;;
        unsafe:create)
            printf 'could not create %s; make sure the home directory is writable' "$LOCK_DIR"
            ;;
        unsafe:owner)
            printf '%s is not owned by the desktop user; remove it and re-run' "$LOCK_DIR"
            ;;
        unsafe:mode)
            printf '%s must be a 0700 directory; run: chmod 700 %s' "$LOCK_DIR" "$LOCK_DIR"
            ;;
        unsafe:lock-symlink)
            printf '%s is a symlink; remove it and re-run' "$LOCK_FILE"
            ;;
        unsafe:lock-type)
            printf '%s is not a regular file; remove it and re-run' "$LOCK_FILE"
            ;;
        unsafe:open)
            printf 'could not open %s as the desktop user; remove it and re-run' "$LOCK_FILE"
            ;;
        unsafe:lock-mode)
            printf 'could not make %s private; run: chmod 600 %s' "$LOCK_FILE" "$LOCK_FILE"
            ;;
        unsafe:priv-drop)
            printf 'could not switch to the desktop user; run this installer as your desktop user and re-run'
            ;;
        *)
            printf 'could not start the install lock as the desktop user; run this installer as your desktop user and re-run'
            ;;
    esac
}

acquire_install_lock() {
    local home user
    home=$(lock_home)
    user=$(lock_user)
    if [[ -z "$home" ]]; then
        lock_guard_failure "no home directory was found; set HOME or run as your desktop user"
    fi
    if [[ -z "$LOCK_BASH" || ! -x "$LOCK_BASH" ]]; then
        lock_guard_failure "bash was not found; run this installer with bash and re-run"
    fi

    LOCK_DIR=$(install_lock_dir_for "$home")
    LOCK_FILE="${LOCK_DIR}/install.lock"

    if ! coproc APEXSHOT_LOCK_HOLD {
        local parent_pid=$$
        local helper_pid=""
        local holder_code
        holder_code=$(declare -f lock_holder_helper)
        trap 'if [[ -n "$helper_pid" ]]; then kill "$helper_pid" 2>/dev/null || true; wait "$helper_pid" 2>/dev/null || true; fi; exit 0' TERM INT HUP
        if [[ $EUID -eq 0 && -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
            if command -v runuser >/dev/null 2>&1; then
                runuser -u "$SUDO_USER" -- "$LOCK_BASH" -c "PATH=/usr/bin:/bin:/usr/sbin:/sbin
$holder_code
lock_holder_helper \"\$@\"" bash "$LOCK_FILE" &
            elif command -v sudo >/dev/null 2>&1; then
                sudo -u "$SUDO_USER" -- "$LOCK_BASH" -c "PATH=/usr/bin:/bin:/usr/sbin:/sbin
$holder_code
lock_holder_helper \"\$@\"" bash "$LOCK_FILE" &
            else
                printf 'unsafe:priv-drop\n'
                exit 3
            fi
        else
            "$LOCK_BASH" -c "$holder_code
lock_holder_helper \"\$@\"" bash "$LOCK_FILE" &
        fi
        helper_pid=$!
        while kill -0 "$parent_pid" 2>/dev/null && kill -0 "$helper_pid" 2>/dev/null; do
            read -t 0.2 -r _ || true
        done
        if kill -0 "$helper_pid" 2>/dev/null; then
            kill "$helper_pid" 2>/dev/null || true
        fi
        wait "$helper_pid"
        exit $?
    }; then
        LOCK_HOLDER_PID=""
        lock_guard_failure "could not start the install lock helper; run this installer as your desktop user"
    fi
    LOCK_HOLDER_PID=$APEXSHOT_LOCK_HOLD_PID
    local holder_read=${APEXSHOT_LOCK_HOLD[0]}
    local held=""
    read -r held <&"$holder_read" || true
    exec {holder_read}<&- || true

    case "$held" in
        locked)
            ;;
        busy)
            wait "$LOCK_HOLDER_PID" 2>/dev/null || true
            LOCK_HOLDER_PID=""
            err "Another ApexShot installation is already running${user:+ for ${user}}."
            info "Wait for it to finish, then run this installer again."
            exit 1
            ;;
        *)
            wait "$LOCK_HOLDER_PID" 2>/dev/null || true
            LOCK_HOLDER_PID=""
            lock_guard_failure "$(lock_holder_message "$held")"
            ;;
    esac
}

release_install_lock() {
    if [[ -n "${LOCK_HOLDER_PID:-}" ]]; then
        kill "$LOCK_HOLDER_PID" 2>/dev/null || true
        wait "$LOCK_HOLDER_PID" 2>/dev/null || true
    fi
    LOCK_HOLDER_PID=""
}

BOLD="\033[1m"
DIM="\033[2m"
RESET="\033[0m"
RED="\033[31m"
GREEN="\033[32m"
YELLOW="\033[33m"
BLUE="\033[34m"
CYAN="\033[36m"

header() {
    clear
    echo -e "${CYAN}${BOLD}"
    echo '    ___    ____  _______  _______ __  ______  ______'
    echo '   /   |  / __ \/ ____/ |/ / ___// / / / __ \/_  __/'
    echo '  / /| | / /_/ / __/  |   /\__ \/ /_/ / / / / / /   '
    echo ' / ___ |/ ____/ /___ /   |___/ / __  / /_/ / / /    '
    echo '/_/  |_/_/   /_____//_/|_/____/_/ /_/\____/ /_/     '
    echo -e "${RESET}"
    echo -e "${DIM}      openSUSE RPM installer${RESET}\n"
}

step() {
    echo -e "\n${BLUE}${BOLD}▶${RESET} ${BOLD}$1${RESET}"
}

ok() {
    echo -e "  ${GREEN}✔${RESET}  $1"
}

warn() {
    echo -e "  ${YELLOW}⚠${RESET}  $1"
}

err() {
    echo -e "  ${RED}✖${RESET}  $1"
}

info() {
    echo -e "  ${DIM}$1${RESET}"
}

run_spinner() {
    local msg=$1
    shift
    echo -e "  ${CYAN}…${RESET} ${msg}"
    "$@"
    ok "$msg"
}

cleanup() {
    if [[ -n "${TMPDIR:-}" && -d "$TMPDIR" ]]; then
        rm -rf "$TMPDIR"
    fi
}

begin_install_attempt() {
    INSTALL_STARTED=1
    INSTALL_COMPLETE=0
    INSTALL_PHASE="download"
    send_install_telemetry "install_started" "started"
}

complete_install_attempt() {
    INSTALL_COMPLETE=1
    INSTALL_PHASE="complete"
    send_install_telemetry "install_completed" "success"
}

on_exit() {
    local rc=$?
    trap - EXIT INT TERM HUP
    cleanup || true
    if [[ ${INSTALL_STARTED:-0} -eq 1 && ${INSTALL_COMPLETE:-0} -eq 0 ]]; then
        send_install_telemetry "install_failed" \
            "$(install_failure_status "${INSTALL_PHASE:-unknown}" "$rc")"
    fi
    release_install_lock
    exit "$rc"
}

telemetry_enabled() {
    case "${APEXSHOT_TELEMETRY:-1}" in
        0|false|FALSE|no|NO|off|OFF) return 1 ;;
        *) return 0 ;;
    esac
}

json_escape() {
    local value=${1:-}
    value=${value//\\/\\\\}
    value=${value//\"/\\\"}
    value=${value//$'\n'/ }
    value=${value//$'\r'/ }
    printf '%s' "$value"
}

telemetry_distro() {
    if [[ -r /etc/os-release ]]; then
        (
            . /etc/os-release
            printf '%s' "${ID:-linux}"
            if [[ -n "${VERSION_ID:-}" ]]; then
                printf ':%s' "$VERSION_ID"
            fi
        )
    else
        printf 'linux'
    fi
}

ensure_install_id() {
    [[ -n "${INSTALL_ID:-}" ]] && return 0
    [[ -z "${HOME:-}" ]] && return 0

    local id_dir="${HOME}/.config/apexshot"
    local id_file="${id_dir}/install_id"

    if [[ -r "$id_file" ]]; then
        INSTALL_ID="$(cat "$id_file" 2>/dev/null || true)"
        [[ -n "$INSTALL_ID" ]] && return 0
    fi

    if command -v uuidgen >/dev/null 2>&1; then
        INSTALL_ID="$(uuidgen)"
    elif [[ -r /proc/sys/kernel/random/uuid ]]; then
        INSTALL_ID="$(cat /proc/sys/kernel/random/uuid)"
    else
        return 0
    fi

    mkdir -p "$id_dir" 2>/dev/null || true
    printf '%s' "$INSTALL_ID" > "$id_file" 2>/dev/null || true
}

send_download_telemetry() {
    telemetry_enabled || return 0
    [[ -z "${INSTALL_ID:-}" ]] && ensure_install_id

    local event=$1
    local asset_type=$2
    local status=${3:-}
    local size_bytes=${4:-0}
    local asset_name=${5:-}
    local distro
    distro=$(telemetry_distro)

    local install_id_json="null"
    [[ -n "$INSTALL_ID" ]] && install_id_json="\"$(json_escape "$INSTALL_ID")\""
    local attempt_id_json="null"
    [[ -n "${ATTEMPT_ID:-}" ]] && attempt_id_json="\"$(json_escape "$ATTEMPT_ID")\""

    local payload
    payload=$(printf '{"event":"%s","script":"%s","distro":"%s","channel":"%s","version":"%s","asset_type":"%s","asset_name":"%s","status":"%s","size_bytes":%s,"install_id":%s,"attempt_id":%s}' \
        "$(json_escape "$event")" \
        "$(json_escape "$SCRIPT_NAME")" \
        "$(json_escape "$distro")" \
        "$(json_escape "$TELEMETRY_CHANNEL")" \
        "$(json_escape "${VERSION:-unknown}")" \
        "$(json_escape "$asset_type")" \
        "$(json_escape "$asset_name")" \
        "$(json_escape "$status")" \
        "$size_bytes" \
        "$install_id_json" \
        "$attempt_id_json")

    (
        curl -fsS -m 2 -H "Content-Type: application/json" -A "ApexShotDownloadTelemetry/${SCRIPT_NAME}" -d "$payload" "$TELEMETRY_URL" >/dev/null 2>&1 || true
    ) &
}

send_install_telemetry() {
    send_download_telemetry "$1" "" "${2:-}" 0 ""
}

install_failure_status() {
    local phase=${1:-unknown}
    local code=${2:-1}
    [[ "$code" =~ ^[0-9]+$ ]] || code=1
    printf '%s_exit_%s' "$phase" "$code"
}

# Release assets are mirrored to Cloudflare (dl.apexshot.org) within minutes of
# a release. Download from the mirror when it has the file and from GitHub
# otherwise. Set APEXSHOT_MIRROR_URL= (empty) to always use GitHub.
release_mirror_url() {
    local prefix="https://github.com/${REPO}/releases/download/"
    if [[ -n "$MIRROR_URL" && "$1" == "$prefix"* ]]; then
        printf '%s/%s' "$MIRROR_URL" "${1#"$prefix"}"
    fi
}

download_file() {
    local url=$1
    local output=$2
    local asset_type=${3:-package}
    local asset_name=${output##*/}

    local mirror_url
    mirror_url=$(release_mirror_url "$url")
    if [[ -n "$mirror_url" ]] && curl -fsSI -m 10 -o /dev/null "$mirror_url" 2>/dev/null; then
        url=$mirror_url
    fi

    send_download_telemetry "download_started" "$asset_type" "started" 0 "$asset_name"

    if curl -fL --progress-bar -o "$output" "$url"; then
        local size_bytes=0
        size_bytes=$(stat -c%s "$output" 2>/dev/null || wc -c < "$output" 2>/dev/null || echo 0)
        send_download_telemetry "download_completed" "$asset_type" "success" "$size_bytes" "$asset_name"
    else
        local status=$?
        send_download_telemetry "download_failed" "$asset_type" "curl_${status}" 0 "$asset_name"
        return "$status"
    fi
}

check_prereqs() {
    step "Checking prerequisites"

    local arch
    arch="$(uname -m)"
    if [[ "$arch" != "x86_64" ]]; then
        err "Prebuilt packages are x86_64 only (this machine: ${arch})."
        exit 1
    fi

    ok "Architecture: x86_64"

    if ! command -v zypper >/dev/null 2>&1; then
        err "This installer is for openSUSE systems with zypper."
        exit 1
    fi

    if [[ $EUID -eq 0 ]]; then
        SUDO=""
    elif command -v sudo >/dev/null 2>&1; then
        SUDO="sudo"
    else
        err "Root or sudo access is required to install ApexShot."
        exit 1
    fi

    if command -v curl >/dev/null 2>&1; then
        ok "curl found"
    else
        err "curl is required but not installed."
        err "Install it with: sudo zypper install curl"
        exit 1
    fi

    ok "zypper found"
}

prime_sudo() {
    if [[ -n "$SUDO" ]]; then
        $SUDO -v
    fi
}

fetch_version() {
    step "Resolving latest release"

    local effective
    effective=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "${RELEASES_URL}/latest" || true)
    VERSION="${effective##*/}"
    if [[ -z "$VERSION" ]] || [[ "$VERSION" == "latest" ]]; then
        err "Could not determine the latest release version."
        err "Please check your internet connection or try again later."
        exit 1
    fi
    ok "Latest version: ${BOLD}${VERSION}${RESET}"
}

install_runtime_dependencies() {
    step "Installing runtime dependencies"

    local deps=(
        curl
        ffmpeg
        gstreamer-plugins-base
        gstreamer-plugins-good
        gstreamer-plugins-bad
        gstreamer-plugin-pipewire
        pipewire
        pipewire-pulseaudio
        tesseract-ocr
        unzip
        wget
        wl-clipboard
        xdg-desktop-portal
        xdg-utils
        update-desktop-files
    )

    prime_sudo
    run_spinner "Installing openSUSE runtime packages" \
        bash -c "${SUDO} zypper --non-interactive install --needed ${deps[*]}"
}

resolve_rpm_url() {
    local rpm_path version_no_v version_re
    # Match only the main binary package, e.g. apexshot-0.4.1-0.x86_64.rpm.
    # The release also carries the debuginfo/debugsource companions and the
    # source RPM; anchoring on "apexshot-<version>-" keeps the installer from
    # grabbing one of those when the release asset order places them first.
    version_no_v="${VERSION#v}"
    version_re=${version_no_v//./\\.}
    rpm_path=$(curl -fsSL "${RELEASES_URL}/expanded_assets/${VERSION}" |
               grep -oE "\"/${REPO}/releases/download/${VERSION}/apexshot-${version_re}-[0-9]+\.x86_64\.rpm\"" |
               head -n 1 | tr -d '"' || true)

    if [[ -z "$rpm_path" ]]; then
        return 1
    fi

    printf 'https://github.com%s' "$rpm_path"
}

download_rpm() {
    step "Downloading ApexShot ${VERSION}"

    TMPDIR=$(mktemp -d -t apexshot-opensuse-install.XXXXXX)

    local rpm_url
    if ! rpm_url=$(resolve_rpm_url); then
        err "Could not find the openSUSE RPM download URL for ${VERSION}."
        err "If this release does not publish an openSUSE RPM yet, try a source install from a checked-out repo."
        exit 1
    fi

    local rpm_file="${TMPDIR}/apexshot-${VERSION#v}.x86_64.rpm"
    info "Downloading openSUSE RPM with progress:"
    if download_file "$rpm_url" "$rpm_file" "opensuse_rpm"; then
        RPM_FILE="$rpm_file"
        ok "Package saved to ${rpm_file}"
    else
        local rc=$?
        err "Package download failed."
        exit "$rc"
    fi
}

install_rpm() {
    step "Installing ApexShot"

    if [[ -z "${RPM_FILE:-}" ]] || [[ ! -f "${RPM_FILE}" ]]; then
        err "RPM file is missing."
        exit 1
    fi

    prime_sudo
    # Release RPMs are currently unsigned, and Tumbleweed refuses to install an
    # unsigned package by default, so pass the global --no-gpg-checks flag
    # (it must precede the `install` subcommand).
    if [[ $FORCE_REINSTALL -eq 1 ]]; then
        run_spinner "Reinstalling package..." \
            bash -c "${SUDO} zypper --non-interactive --no-gpg-checks install --force '${RPM_FILE}'"
    else
        run_spinner "Installing package..." \
            bash -c "${SUDO} zypper --non-interactive --no-gpg-checks install '${RPM_FILE}'"
    fi

    ok "ApexShot installed"
}

install_from_source() {
    step "Falling back to source installation"
    info "Published openSUSE RPM not available; using the source installer path is no longer embedded here."
    err "Use a checked-out repo copy if you need a source install."
    exit 1
}

installed_apexshot_version() {
    if ! command -v apexshot >/dev/null 2>&1 && [[ ! -x /usr/bin/apexshot ]]; then
        return 0
    fi
    local bin="apexshot"
    [[ -x /usr/bin/apexshot ]] && bin="/usr/bin/apexshot"
    "$bin" --version 2>/dev/null | awk '/^apexshot / { print $2; exit }'
}

run_as_desktop_user() {
    if [[ $EUID -ne 0 ]]; then
        "$@"
        return $?
    fi
    local user="${SUDO_USER:-}"
    if [[ -z "$user" || "$user" == "root" ]]; then
        return 1
    fi
    local target_uid runtime_dir bus_address
    target_uid=$(id -u "$user" 2>/dev/null || true)
    runtime_dir="${XDG_RUNTIME_DIR:-/run/user/${target_uid}}"
    bus_address="${DBUS_SESSION_BUS_ADDRESS:-unix:path=${runtime_dir}/bus}"
    local -a session_env=(
        "DISPLAY=${DISPLAY:-}"
        "WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-}"
        "XDG_SESSION_TYPE=${XDG_SESSION_TYPE:-}"
        "XDG_CURRENT_DESKTOP=${XDG_CURRENT_DESKTOP:-}"
        "XDG_RUNTIME_DIR=${runtime_dir}"
        "DBUS_SESSION_BUS_ADDRESS=${bus_address}"
    )
    # Preserve an explicit opt-out or endpoint override; leave an unset
    # variable unset so the app keeps its configured default.
    if [[ -n "${APEXSHOT_TELEMETRY+x}" ]]; then
        session_env+=("APEXSHOT_TELEMETRY=${APEXSHOT_TELEMETRY}")
    fi
    if [[ -n "${APEXSHOT_TELEMETRY_URL+x}" ]]; then
        session_env+=("APEXSHOT_TELEMETRY_URL=${APEXSHOT_TELEMETRY_URL}")
    fi
    if [[ -n "${APEXSHOT_LAUNCH_ATTEMPT_ID:-}" ]]; then
        session_env+=(
            "APEXSHOT_LAUNCH_ATTEMPT_ID=${APEXSHOT_LAUNCH_ATTEMPT_ID}"
            "APEXSHOT_LAUNCH_SCRIPT=${APEXSHOT_LAUNCH_SCRIPT:-}"
            "APEXSHOT_LAUNCH_VERSION=${APEXSHOT_LAUNCH_VERSION:-}"
        )
    fi
    if command -v sudo >/dev/null 2>&1; then
        sudo -u "$user" env "${session_env[@]}" "$@"
    elif command -v runuser >/dev/null 2>&1; then
        runuser -u "$user" -- env "${session_env[@]}" "$@"
    else
        return 1
    fi
}

# Report that a launch was requested, not that a window is visible. A detached
# process cannot confirm a mapped window; only an immediate spawn failure is
# reported as launch_failed.
spawn_desktop_ui() {
    local bin=$1
    run_as_desktop_user bash -c '
        bin=$1
        APEXSHOT_LAUNCH_ATTEMPT_ID= APEXSHOT_LAUNCH_SCRIPT= APEXSHOT_LAUNCH_VERSION= nohup "$bin" daemon >/dev/null 2>&1 &
        sleep 0.6
        nohup "$bin" >/dev/null 2>&1 &
        ui=$!
        sleep 0.4
        if [[ -r "/proc/${ui}/stat" ]]; then
            read -r _ _ state _ < "/proc/${ui}/stat"
            [[ "$state" == "Z" ]] || exit 0
        fi
        wait "$ui"
        exit $?
    ' bash "$bin"
}

post_install_launch() {
    step "Starting ApexShot"

    if [[ -z "${DISPLAY:-}" && -z "${WAYLAND_DISPLAY:-}" ]]; then
        info "No graphical session detected. Open ApexShot from the app menu after login."
        send_install_telemetry "launch_skipped" "no_display"
        return 0
    fi

    local bin="/usr/bin/apexshot"
    if [[ ! -x "$bin" ]]; then
        if command -v apexshot >/dev/null 2>&1; then
            bin="$(command -v apexshot)"
        else
            warn "apexshot binary not found; open it from the app menu after install."
            send_install_telemetry "launch_skipped" "binary_missing"
            return 0
        fi
    fi

    unset APEXSHOT_LAUNCH_ATTEMPT_ID APEXSHOT_LAUNCH_SCRIPT APEXSHOT_LAUNCH_VERSION
    if telemetry_enabled; then
        export APEXSHOT_LAUNCH_ATTEMPT_ID="${ATTEMPT_ID:-}"
        export APEXSHOT_LAUNCH_SCRIPT="${SCRIPT_NAME}"
        export APEXSHOT_LAUNCH_VERSION="${VERSION:-}"
    fi

    if spawn_desktop_ui "$bin"; then
        ok "Requested ApexShot to start."
        info "Look for the tray icon, or finish setup in the window if it opens."
        send_install_telemetry "launch_requested" "requested"
        return 0
    else
        local rc=$?
    fi

    if [[ $EUID -eq 0 && -z "${SUDO_USER:-}" ]]; then
        info "Could not launch the GUI as a desktop user. Open ApexShot from the app menu."
        send_install_telemetry "launch_skipped" "no_desktop_user"
        return 0
    fi

    warn "ApexShot is installed, but its graphical launch could not start."
    info "Open ApexShot from the app menu."
    send_install_telemetry "launch_failed" "launch_exit_${rc}"
    return 0
}

summary() {
    echo -e "\n${GREEN}${BOLD}═══════════════════════════════════════════════════════${RESET}"
    echo -e "${GREEN}${BOLD}  ApexShot is installed for openSUSE${RESET}\n"
    echo -e "  Version:   ${BOLD}${VERSION}${RESET}"
    echo -e "  Binary:    ${BOLD}/usr/bin/apexshot${RESET}"
    echo -e "\n  ${BOLD}How to use:${RESET}"
    echo -e "    Open ${BOLD}ApexShot${RESET} from the app menu (Settings / first-run setup)"
    echo -e "    Tray icon + hotkeys handle day-to-day capture"
    echo -e "  Update:    ${DIM}curl -fsSL https://raw.githubusercontent.com/${REPO}/main/scripts/opensuse-update.sh | bash${RESET}"
    echo -e "  Remove:    ${DIM}sudo zypper remove apexshot${RESET}"
    echo -e "  ${DIM}Re-run this installer with --force to re-download the package.${RESET}"
    echo -e "${GREEN}${BOLD}═══════════════════════════════════════════════════════${RESET}\n"
}

main() {
    trap on_exit EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    trap 'exit 129' HUP

    while [[ $# -gt 0 ]]; do
        case "$1" in
            --force)
                FORCE_REINSTALL=1
                ;;
            --from-source)
                FROM_SOURCE=1
                ;;
            *)
                err "Unknown option: $1"
                exit 1
                ;;
        esac
        shift
    done

    acquire_install_lock
    ATTEMPT_ID="$(generate_attempt_id)"

    header
    check_prereqs
    fetch_version

    local latest_ver="${VERSION#v}"
    local current_ver
    current_ver="$(installed_apexshot_version || true)"
    if [[ $FORCE_REINSTALL -eq 0 && $FROM_SOURCE -eq 0 && -n "$current_ver" && "$current_ver" == "$latest_ver" ]]; then
        ok "ApexShot ${BOLD}${current_ver}${RESET} is already installed"
        info "Skipping re-download. Use --force to reinstall the package."
        # No install_started for this attempt: the existing install already
        # satisfies it, so report that instead of a new installation.
        send_install_telemetry "install_completed" "already_installed"
        post_install_launch
        summary
        return 0
    fi

    begin_install_attempt
    if [[ $FROM_SOURCE -eq 1 ]]; then
        INSTALL_PHASE="source"
        install_from_source
    fi
    INSTALL_PHASE="download"
    download_rpm
    INSTALL_PHASE="dependencies"
    install_runtime_dependencies
    INSTALL_PHASE="package"
    install_rpm
    complete_install_attempt
    INSTALL_PHASE="launch"
    post_install_launch
    summary
}

main "$@"
