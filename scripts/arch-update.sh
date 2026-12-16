#!/bin/bash
# shellcheck shell=bash
set -euo pipefail

# ============================================================================
# ApexShot Arch Linux Updater
# A stylish terminal UI for updating ApexShot on Arch-based systems.
# Usage: curl -fsSL https://raw.githubusercontent.com/apex-shot/apexshot/main/scripts/arch-update.sh | bash
# ============================================================================

REPO="apex-shot/apexshot"
RELEASES_URL="https://github.com/${REPO}/releases"
EXT_UUID="apexshot-gnome-integration@apexshot.github.io"
VERSION=""
TMPDIR=""
SUDO=""
SCRIPT_NAME="arch-update"
TELEMETRY_CHANNEL="update"
TELEMETRY_URL="${APEXSHOT_TELEMETRY_URL:-https://apexshot.org/api/download-telemetry}"
MIRROR_URL="${APEXSHOT_MIRROR_URL-https://dl.apexshot.org}"
INSTALL_ID=""

SCRIPT_SOURCE="${BASH_SOURCE[0]:-}"
SCRIPT_DIR=""
if [[ -n "$SCRIPT_SOURCE" ]]; then
    SCRIPT_DIR="$(cd "$(dirname "$SCRIPT_SOURCE")" && pwd)"
fi

handoff_if_wrong_distro() {
    if ! command -v pacman >/dev/null 2>&1 && { command -v apt >/dev/null 2>&1 || command -v dpkg >/dev/null 2>&1; }; then
        echo "Ubuntu/Debian detected; switching to the Ubuntu/Debian updater."
        if [[ -n "$SCRIPT_DIR" && -f "${SCRIPT_DIR}/ubuntu-update.sh" ]]; then
            exec bash "${SCRIPT_DIR}/ubuntu-update.sh" "$@"
        fi
        exec bash -c "$(curl -fsSL https://raw.githubusercontent.com/${REPO}/main/scripts/ubuntu-update.sh)"
    fi
}

refuse_if_steamos() {
    local id=""
    if [[ -r /etc/os-release ]]; then
        # shellcheck disable=SC1091
        id="$(. /etc/os-release && printf '%s' "${ID:-}")"
    fi
    if [[ "${id}" != "steamos" ]] && [[ ! -e /etc/steamos-release ]] && ! command -v steamos-readonly >/dev/null 2>&1; then
        return 0
    fi

    echo "SteamOS is not supported by the ApexShot updater." >&2
    echo >&2
    echo "SteamOS is Arch-based, so this script looks like it should work. It will not:" >&2
    echo "the root filesystem is read-only, pacman keys are not initialized, and SteamOS" >&2
    echo "updates wipe anything pacman installs under /usr." >&2
    echo >&2
    echo "If you want Steam Deck / SteamOS support, please open an issue:" >&2
    echo "https://github.com/${REPO}/issues" >&2
    exit 1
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
    echo -e "${DIM}              Arch Linux update in progress...${RESET}\n"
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

spinner() {
    local pid=$1
    local msg=$2
    local spin=('⠋' '⠙' '⠹' '⠸' '⠼' '⠴' '⠦' '⠧' '⠇' '⠏')
    local i=0
    while kill -0 "$pid" 2>/dev/null; do
        printf "\r  ${CYAN}%s${RESET} %s" "${spin[$i]}" "$msg"
        i=$(( (i + 1) % 10 ))
        sleep 0.08
    done
    wait "$pid"
    local rc=$?
    if [[ $rc -eq 0 ]]; then
        printf "\r  ${GREEN}✔${RESET} %s\n" "$msg"
    else
        printf "\r  ${RED}✖${RESET} %s\n" "$msg"
    fi
    return $rc
}

run_spinner() {
    local msg=$1
    shift
    ("$@") &
    spinner $! "$msg"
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

    local payload
    payload=$(printf '{"event":"%s","script":"%s","distro":"%s","channel":"%s","version":"%s","asset_type":"%s","asset_name":"%s","status":"%s","size_bytes":%s,"install_id":%s}' \
        "$(json_escape "$event")" \
        "$(json_escape "$SCRIPT_NAME")" \
        "$(json_escape "$distro")" \
        "$(json_escape "$TELEMETRY_CHANNEL")" \
        "$(json_escape "${VERSION:-unknown}")" \
        "$(json_escape "$asset_type")" \
        "$(json_escape "$asset_name")" \
        "$(json_escape "$status")" \
        "$size_bytes" \
        "$install_id_json")

    (curl -fsS -m 2 -H "Content-Type: application/json" -A "ApexShotDownloadTelemetry/${SCRIPT_NAME}" -d "$payload" "$TELEMETRY_URL" >/dev/null 2>&1 || true) &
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

    # Use -# for simple "#" progress bar that works across all terminals.
    # Fall back to -sS (silent+show-errors) if stderr is not a TTY.
    local curl_opts=(-fL)
    if [[ -t 2 ]]; then
        curl_opts+=(-#)
    else
        curl_opts+=(-sS)
    fi

    if curl "${curl_opts[@]}" -o "$output" "$url"; then
        local size_bytes=0
        size_bytes=$(stat -c%s "$output" 2>/dev/null || wc -c < "$output" 2>/dev/null || echo 0)
        send_download_telemetry "download_completed" "$asset_type" "success" "$size_bytes" "$asset_name"
    else
        local rc=$?
        send_download_telemetry "download_failed" "$asset_type" "curl_${rc}" 0 "$asset_name"
        err "Download failed (curl exit code ${rc})"
        err "URL: ${url}"
        return "$rc"
    fi
}

latest_release_tag() {
    local effective tag
    effective=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "${RELEASES_URL}/latest" || true)
    tag="${effective##*/}"

    if [[ -z "$tag" ]] || [[ "$tag" == "latest" ]]; then
        printf '%s' "${VERSION}"
    else
        printf '%s' "$tag"
    fi
}

resolve_latest_gnome_extension_url() {
    local extension_version
    extension_version=$(latest_release_tag)
    if [[ -z "$extension_version" ]]; then
        return 1
    fi

    local zip_path
    zip_path=$(curl -fsSL "${RELEASES_URL}/expanded_assets/${extension_version}" |
               grep -oE "/${REPO}/releases/download/${extension_version}/[^\"]*apexshot-gnome-integration\.zip" |
               head -n 1 || true)

    if [[ -z "$zip_path" ]]; then
        return 1
    fi

    printf 'https://github.com%s' "$zip_path"
}

is_gnome_session() {
    local desktop="${XDG_CURRENT_DESKTOP:-}:${XDG_SESSION_DESKTOP:-}:${DESKTOP_SESSION:-}"
    [[ -n "${GNOME_SETUP_DISPLAY:-}" ]] || [[ "${desktop,,}" == *gnome* ]]
}

should_skip_gnome_extension() {
    case "${APEXSHOT_SKIP_GNOME_EXTENSION:-}" in
        1|true|TRUE|yes|YES|on|ON) return 0 ;;
    esac

    ! is_gnome_session
}

# Prompt the user for their sudo password up front so the subsequent
# commands inside a spinner don't have their prompt clobbered by the
# spinner output. No-op when running as root.
prime_sudo() {
    if [[ -n "$SUDO" ]]; then
        $SUDO -v
    fi
}

is_apexshot_binary() {
    local path=$1
    [[ -x "$path" ]] || return 1
    "$path" --version 2>/dev/null | grep -Eq '^apexshot [0-9]+\.[0-9]+\.[0-9]+'
}

move_shadowing_local_binary() {
    local name=$1
    local local_path="/usr/local/bin/${name}"
    local package_path="/usr/bin/${name}"

    [[ -e "$local_path" && -e "$package_path" ]] || return 0
    [[ "$local_path" -ef "$package_path" ]] && return 0
    [[ -x "$local_path" ]] || return 0

    if [[ "$name" == "apexshot" ]] && ! is_apexshot_binary "$local_path"; then
        warn "Leaving ${local_path} in place because it does not look like an ApexShot binary."
        return 0
    fi

    local backup="${local_path}.pre-package-update.$(date +%Y%m%d%H%M%S)"
    prime_sudo
    ${SUDO} mv "$local_path" "$backup"
    ok "Moved stale ${local_path} to ${backup}"
}

cleanup_shadowing_local_binaries() {
    step "Checking command path"

    move_shadowing_local_binary apexshot
    move_shadowing_local_binary apexshot-capture
    move_shadowing_local_binary apexshot-native-host

    hash -r 2>/dev/null || true
    if [[ "$(command -v apexshot 2>/dev/null || true)" != "/usr/bin/apexshot" ]]; then
        warn "apexshot still resolves to $(command -v apexshot 2>/dev/null || echo '<not found>')"
        info "Check your PATH for another stale ApexShot binary."
    else
        ok "apexshot now resolves to /usr/bin/apexshot"
    fi
}

run_gnome_extensions() {
    if [[ $EUID -eq 0 ]] && [[ -n "${SUDO_USER:-}" ]] && [[ "${SUDO_USER}" != "root" ]]; then
        local target_uid runtime_dir bus_address
        target_uid=$(id -u "${SUDO_USER}" 2>/dev/null || true)
        if [[ -n "$target_uid" ]]; then
            runtime_dir="${XDG_RUNTIME_DIR:-/run/user/${target_uid}}"
            bus_address="${DBUS_SESSION_BUS_ADDRESS:-unix:path=${runtime_dir}/bus}"
            if command -v sudo >/dev/null 2>&1; then
                sudo -u "${SUDO_USER}" env XDG_RUNTIME_DIR="${runtime_dir}" DBUS_SESSION_BUS_ADDRESS="${bus_address}" gnome-extensions "$@"
            else
                runuser -u "${SUDO_USER}" -- env XDG_RUNTIME_DIR="${runtime_dir}" DBUS_SESSION_BUS_ADDRESS="${bus_address}" gnome-extensions "$@"
            fi
            return
        fi
    fi

    gnome-extensions "$@"
}

install_gnome_extension_files() {
    local zip_file=$1

    if ! command -v unzip >/dev/null 2>&1; then
        return 1
    fi

    local target_user="" target_home="${HOME:-}" target_uid="" target_gid=""
    if [[ $EUID -eq 0 ]] && [[ -n "${SUDO_USER:-}" ]] && [[ "${SUDO_USER}" != "root" ]]; then
        target_user="${SUDO_USER}"
        target_home=$(getent passwd "${target_user}" 2>/dev/null | cut -d: -f6)
        target_uid=$(id -u "${target_user}" 2>/dev/null || true)
        target_gid=$(id -g "${target_user}" 2>/dev/null || true)
    fi

    if [[ -z "$target_home" ]]; then
        return 1
    fi

    local ext_parent="${target_home}/.local/share/gnome-shell/extensions"
    local ext_dir="${ext_parent}/${EXT_UUID}"
    rm -rf "${ext_dir}"
    mkdir -p "${ext_dir}"
    unzip -q "${zip_file}" -d "${ext_dir}"

    if [[ -n "$target_uid" ]] && [[ -n "$target_gid" ]]; then
        chown -R "${target_uid}:${target_gid}" "${ext_dir}"
    fi
}

cleanup() {
    if [[ -n "${TMPDIR:-}" ]] && [[ -d "$TMPDIR" ]]; then
        rm -rf "$TMPDIR"
    fi
}

check_prereqs() {
    step "Checking prerequisites"

    if command -v pacman >/dev/null 2>&1; then
        ok "pacman package manager found"
    else
        err "This updater is designed for Arch Linux and pacman-based systems."
        exit 1
    fi

    if [[ $EUID -eq 0 ]]; then
        SUDO=""
    elif command -v sudo >/dev/null 2>&1; then
        SUDO="sudo"
    else
        err "Root or sudo access is required to update packages."
        exit 1
    fi

    if command -v curl >/dev/null 2>&1; then
        ok "curl found"
    else
        warn "curl not found — installing via pacman..."
        prime_sudo
        run_spinner "Installing curl..." bash -c "${SUDO} pacman -S --noconfirm curl"
        ok "curl installed"
    fi
}

detect_current_version() {
    step "Detecting installed version"

    local current=""
    if command -v apexshot >/dev/null 2>&1; then
        current=$(apexshot --version 2>/dev/null || echo "")
    fi

    if [[ -n "$current" ]]; then
        ok "Currently installed: ${BOLD}${current}${RESET}"
    else
        warn "Could not detect current ApexShot version"
        info "Continuing with package update..."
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

update_from_release() {
    step "Updating from GitHub release"

    fetch_version
    TMPDIR=$(mktemp -d -t apexshot-arch-update.XXXXXX)

    local pkg_path
    pkg_path=$(curl -fsSL "${RELEASES_URL}/expanded_assets/${VERSION}" |
               grep -oE "/${REPO}/releases/download/${VERSION}/[^\"]*x86_64\.pkg\.tar\.zst" |
               head -n 1)
    local pkg_url=""
    [[ -n "$pkg_path" ]] && pkg_url="https://github.com${pkg_path}"

    if [[ -z "$pkg_url" ]]; then
        err "Could not find the Arch package download URL."
        exit 1
    fi

    local pkg_file="${TMPDIR}/apexshot_${VERSION}_x86_64.pkg.tar.zst"
    info "Downloading Arch package:"
    if ! download_file "$pkg_url" "$pkg_file" "arch_package"; then
        err "Could not download the Arch package. Check your internet connection."
        exit 1
    fi
    ok "Package saved to ${pkg_file}"

    info "Stopping any running ApexShot daemon..."
    killall -9 apexshot 2>/dev/null || true

    prime_sudo
    info "Installing package with pacman:"
    ${SUDO} pacman -U --noconfirm --overwrite 'usr/share/apexshot/sounds/*.ogg' "${pkg_file}"
    ok "ApexShot updated to ${VERSION}"
}

update_gnome_extension() {
    step "Updating GNOME Shell extension"

    if should_skip_gnome_extension; then
        info "Skipping GNOME extension update because this does not look like a GNOME session."
        return
    fi

    local zip_url
    if ! zip_url=$(resolve_latest_gnome_extension_url); then
        warn "Latest GNOME extension zip not found in releases - package files were updated, but the user extension was not refreshed."
        return
    fi

    local zip_file="${TMPDIR}/apexshot-gnome-integration.zip"
    info "Downloading GNOME extension:"
    if ! download_file "$zip_url" "$zip_file" "gnome_extension"; then
        warn "Could not download the GNOME extension. Skipping extension update."
        return
    fi

    if ! command -v gnome-extensions >/dev/null 2>&1; then
        warn "gnome-extensions CLI not found - installing extension files directly."
        if install_gnome_extension_files "${zip_file}"; then
            ok "GNOME extension files updated"
            info "Log out and back in, then run: gnome-extensions enable ${EXT_UUID}"
        else
            warn "Could not update GNOME extension files automatically."
        fi
        return
    fi

    local was_enabled=0
    if run_gnome_extensions list --enabled 2>/dev/null | grep -Fxq "${EXT_UUID}"; then
        was_enabled=1
    fi

    run_gnome_extensions disable "${EXT_UUID}" >/dev/null 2>&1 || true
    if ! run_gnome_extensions install --force "${zip_file}" >/dev/null 2>&1; then
        warn "gnome-extensions install failed - replacing user extension files directly."
        if ! install_gnome_extension_files "${zip_file}"; then
            if [[ $was_enabled -eq 1 ]]; then
                run_gnome_extensions enable "${EXT_UUID}" >/dev/null 2>&1 || true
            fi
            err "Could not install the GNOME extension update."
            err "Try logging out and back in, then run this updater again."
            exit 1
        fi
    fi

    if run_gnome_extensions enable "${EXT_UUID}" >/dev/null 2>&1; then
        ok "GNOME extension updated and enabled"
    else
        warn "GNOME extension files were updated, but GNOME could not enable it in this session."
        info "Log out and back in, then run: gnome-extensions enable ${EXT_UUID}"
    fi
}

# --- Start updated application -----------------------------------------------

# Run a command as the desktop user (not root) with session bus env when possible.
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
    if command -v sudo >/dev/null 2>&1; then
        sudo -u "$user" \
            env \
            DISPLAY="${DISPLAY:-}" \
            WAYLAND_DISPLAY="${WAYLAND_DISPLAY:-}" \
            XDG_SESSION_TYPE="${XDG_SESSION_TYPE:-}" \
            XDG_CURRENT_DESKTOP="${XDG_CURRENT_DESKTOP:-}" \
            XDG_RUNTIME_DIR="${runtime_dir}" \
            DBUS_SESSION_BUS_ADDRESS="${bus_address}" \
            "$@"
    elif command -v runuser >/dev/null 2>&1; then
        runuser -u "$user" -- \
            env \
            DISPLAY="${DISPLAY:-}" \
            WAYLAND_DISPLAY="${WAYLAND_DISPLAY:-}" \
            XDG_SESSION_TYPE="${XDG_SESSION_TYPE:-}" \
            XDG_CURRENT_DESKTOP="${XDG_CURRENT_DESKTOP:-}" \
            XDG_RUNTIME_DIR="${runtime_dir}" \
            DBUS_SESSION_BUS_ADDRESS="${bus_address}" \
            "$@"
    else
        return 1
    fi
}

post_update_launch() {
    step "Starting ApexShot"

    if [[ -z "${DISPLAY:-}" && -z "${WAYLAND_DISPLAY:-}" ]]; then
        info "No graphical session detected. Open ApexShot from the app menu after login."
        return 0
    fi

    local bin="/usr/bin/apexshot"
    if [[ ! -x "$bin" ]]; then
        warn "apexshot binary not found; open it from the app menu after update."
        return 0
    fi

    if ! run_as_desktop_user bash -c "
        '${bin}' daemon >/dev/null 2>&1 &
        sleep 0.6
        '${bin}' >/dev/null 2>&1 &
        true
    "; then
        if [[ $EUID -ne 0 ]]; then
            nohup "$bin" daemon >/dev/null 2>&1 &
            disown 2>/dev/null || true
            sleep 0.6
            nohup "$bin" >/dev/null 2>&1 &
            disown 2>/dev/null || true
            ok "Opened ApexShot (tray daemon + settings window)"
        else
            info "Could not launch GUI as a desktop user. Open ApexShot from the app menu."
        fi
        return 0
    fi

    ok "Opened ApexShot (tray daemon + settings window)"
}

summary() {
    echo -e "\n${GREEN}${BOLD}═══════════════════════════════════════════════════════${RESET}"
    echo -e "${GREEN}${BOLD}  ApexShot is up to date!${RESET}\n"
    echo -e "  Version:   ${BOLD}${VERSION}${RESET}"
    echo -e "  Binary:    ${BOLD}/usr/bin/apexshot${RESET}"
    echo -e "\n  ${BOLD}Quick start:${RESET}"
    echo -e "    apexshot capture screen    # Full-screen screenshot"
    echo -e "    apexshot capture area      # Area selection"
    echo -e "    apexshot record screen     # Start recording"
    echo -e "    apexshot settings          # Open settings"
    echo -e "${GREEN}${BOLD}═══════════════════════════════════════════════════════${RESET}\n"
}

main() {
    trap cleanup EXIT

    handoff_if_wrong_distro "$@"
    refuse_if_steamos
    header
    check_prereqs
    detect_current_version
    update_from_release
    cleanup_shadowing_local_binaries
    update_gnome_extension
    post_update_launch
    summary
}

main "$@"
