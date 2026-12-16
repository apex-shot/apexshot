#!/usr/bin/env python3
"""Behavioural tests for the four standalone Linux installers.

Every test runs a real installer script against a temporary PATH whose package
managers, curl, sudo, and apexshot binary are mocks. Nothing installs a package,
touches the network, or needs a desktop session.
"""

from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time
import unittest


ROOT = Path(__file__).resolve().parent
INSTALLERS = {
    "arch": ROOT / "arch-install.sh",
    "ubuntu": ROOT / "ubuntu-install.sh",
    "fedora": ROOT / "fedora-install.sh",
    "opensuse": ROOT / "opensuse-install.sh",
}
ASSETS = {
    "arch": "apexshot-9.9.9-x86_64.pkg.tar.zst",
    "ubuntu": "apexshot_9.9.9_amd64.deb",
    "fedora": "apexshot-9.9.9-1.fc99.x86_64.rpm",
    "opensuse": "apexshot-9.9.9-0.x86_64.rpm",
}
PACKAGE_EVENTS = {"install_started", "install_completed", "install_failed"}
LAUNCH_EVENTS = {"launch_requested", "launch_failed", "launch_skipped"}

SYSTEM_COMMANDS = (
    "sh",
    "bash",
    "cat",
    "tr",
    "dirname",
    "uname",
    "mktemp",
    "rm",
    "mv",
    "mkdir",
    "chmod",
    "chown",
    "stat",
    "wc",
    "sleep",
    "date",
    "grep",
    "head",
    "sed",
    "cut",
    "tar",
    "flock",
    "nohup",
    "env",
    "getent",
    "id",
    "od",
    "awk",
)

TELEMETRY_URL = "https://telemetry.invalid/api/download-telemetry"

PACKAGE_MANAGER_STUB = """#!/bin/sh
printf '%s\\n' "$*" >> "$APEXSHOT_TEST_PM_LOG"
package=0
case "$*" in
    *--reinstall*|*.rpm*|*"-U "*) package=1 ;;
esac
if [ "$package" = 1 ]; then
    if [ -n "${APEXSHOT_TEST_PACKAGE_STDERR:-}" ]; then
        printf '%s\n' "$APEXSHOT_TEST_PACKAGE_STDERR" >&2
    fi
    if [ -n "${APEXSHOT_TEST_PACKAGE_STARTED:-}" ]; then
        : > "$APEXSHOT_TEST_PACKAGE_STARTED"
    fi
    if [ -n "${APEXSHOT_TEST_BLOCK_PACKAGE:-}" ]; then
        while [ ! -e "$APEXSHOT_TEST_BLOCK_PACKAGE" ]; do
            [ -d "${APEXSHOT_TEST_BLOCK_PACKAGE%/*}" ] || exit 0
            sleep 0.05
        done
    fi
    if [ "${APEXSHOT_TEST_FAIL_PACKAGE:-0}" = 1 ]; then
        exit 7
    fi
fi
exit 0
"""

CURL_STUB = """#!/bin/sh
payload=""
out=""
previous=""
for argument in "$@"; do
    case "$previous" in
        -d) payload="$argument" ;;
        -o) out="$argument" ;;
    esac
    previous="$argument"
done

case " $* " in
    *" -d "*)
        printf '%s\\n' "$payload" >> "$APEXSHOT_TEST_TELEMETRY_LOG"
        if [ -n "${APEXSHOT_TEST_TELEMETRY_HOLD:-}" ]; then
            while [ ! -e "$APEXSHOT_TEST_TELEMETRY_HOLD" ]; do
                sleep 0.05
            done
        fi
        exit 0
        ;;
esac

case "$*" in
    *"/releases/latest"*)
        printf '%s' 'https://github.com/apex-shot/apexshot/releases/tag/v9.9.9'
        exit 0
        ;;
    *expanded_assets*)
        printf '<a href="/apex-shot/apexshot/releases/download/v9.9.9/%s">' "$APEXSHOT_TEST_ASSET"
        exit 0
        ;;
esac

case "$*" in
    *fsSI*)
        exit 22
        ;;
esac

case "$*" in
    *releases/download*)
        if [ -n "$out" ] && [ "$out" != "/dev/null" ]; then
            printf 'mock package' > "$out"
        fi
        if [ "${APEXSHOT_TEST_FAIL_DOWNLOAD:-0}" = 1 ]; then
            exit 22
        fi
        exit 0
        ;;
esac

exit 0
"""

APEXSHOT_STUB = """#!/bin/sh
case "${1:-}" in
    --version)
        if [ -n "${APEXSHOT_TEST_INSTALLED_VERSION:-}" ]; then
            printf 'apexshot %s\\n' "$APEXSHOT_TEST_INSTALLED_VERSION"
            exit 0
        fi
        exit 1
        ;;
esac
if [ "${1:-}" = daemon ] && [ -n "${APEXSHOT_TEST_DAEMON_ENV_FILE:-}" ]; then
    printf '%s|%s|%s\n' "${APEXSHOT_LAUNCH_ATTEMPT_ID:-}" "${APEXSHOT_LAUNCH_SCRIPT:-}" "${APEXSHOT_LAUNCH_VERSION:-}" >> "$APEXSHOT_TEST_DAEMON_ENV_FILE"
fi
if [ "$#" -eq 0 ] && [ -n "${APEXSHOT_TEST_LAUNCH_ENV_FILE:-}" ]; then
    printf '%s|%s|%s\n' "${APEXSHOT_LAUNCH_ATTEMPT_ID:-}" "${APEXSHOT_LAUNCH_SCRIPT:-}" "${APEXSHOT_LAUNCH_VERSION:-}" >> "$APEXSHOT_TEST_LAUNCH_ENV_FILE"
fi
if [ "$#" -eq 0 ] && [ -n "${APEXSHOT_TEST_APP_ENV_FILE:-}" ]; then
    printf '%s|%s\n' "${APEXSHOT_TELEMETRY-__unset__}" "${APEXSHOT_TELEMETRY_URL-__unset__}" >> "$APEXSHOT_TEST_APP_ENV_FILE"
fi
if [ -n "${APEXSHOT_TEST_GUI_PID_FILE:-}" ]; then
    printf '%s\\n' "$$" >> "$APEXSHOT_TEST_GUI_PID_FILE"
fi
if [ "${APEXSHOT_TEST_GUI_FAIL:-0}" = 1 ]; then
    exit 9
fi
exec sleep 60
"""


class InstallerEnvironment:
    def __init__(self, distro: str):
        self.distro = distro
        self._temporary = tempfile.TemporaryDirectory(prefix=f"apexshot-{distro}-test-")
        self.root = Path(self._temporary.name)
        self.home = self.root / "home"
        self.state = self.root / "state"
        self.scratch = self.root / "tmp"
        self.bin = self.root / "bin"
        for directory in (self.home, self.state, self.scratch, self.bin):
            directory.mkdir(parents=True)
        self.telemetry_log = self.root / "telemetry.jsonl"
        self.package_log = self.root / "packages.log"
        self.package_started = self.root / "package-started"
        self.package_release = self.root / "package-release"
        self.gui_pid_file = self.root / "gui.pids"
        self.launch_env_file = self.root / "launch-env.txt"
        self.daemon_env_file = self.root / "daemon-env.txt"
        self.app_env_file = self.root / "app-env.txt"
        self.telemetry_hold = self.root / "telemetry-hold"
        self.stdout_log = self.root / "stdout.log"
        self.stderr_log = self.root / "stderr.log"
        self._stdout_handle = None
        self._stderr_handle = None
        self._write_stubs()
        self.script = self._script_copy()

    def close(self):
        for handle in (self._stdout_handle, self._stderr_handle):
            if handle is not None:
                handle.close()
        self._temporary.cleanup()

    def _script_copy(self, distro=None):
        # The host may have its own /usr/bin/apexshot. Point the installer's
        # absolute lookup at this sandbox so a test can never query or launch
        # the host install.
        distro = distro or self.distro
        source = INSTALLERS[distro].read_text()
        mock_binary = str(self.home / ".local" / "bin" / "apexshot")
        source = source.replace("/usr/local/bin/apexshot", mock_binary)
        source = source.replace("/usr/bin/apexshot", mock_binary)
        path = self.root / INSTALLERS[distro].name
        path.write_text(source)
        path.chmod(0o755)
        return path

    def add_script(self, distro):
        return self._script_copy(distro)

    def write(self, name: str, text: str):
        path = self.bin / name
        path.write_text(text)
        path.chmod(0o755)
        return path

    def _symlink_system_commands(self):
        for name in SYSTEM_COMMANDS:
            source = shutil.which(name)
            if source is None:
                if name in {"flock", "nohup", "tar", "od"}:
                    continue
                raise AssertionError(f"test host is missing {name}")
            (self.bin / name).symlink_to(source)

    def _write_stubs(self):
        self._symlink_system_commands()
        self.write(
            "sudo",
            "#!/bin/sh\n"
            "if [ \"${1:-}\" = \"-v\" ]; then exit 0; fi\n"
            "exec \"$@\"\n",
        )
        for manager in ("apt", "apt-cache", "apt-get", "dnf", "zypper", "pacman", "yay"):
            self.write(manager, PACKAGE_MANAGER_STUB)
        self.write(
            "dpkg",
            "#!/bin/sh\n"
            "if [ \"${1:-}\" = \"-s\" ] && [ \"${2:-}\" = \"libgtk4-layer-shell0\" ]; then\n"
            "    exit 0\n"
            "fi\n"
            "exit 1\n",
        )
        self.write("dpkg-deb", "#!/bin/sh\nexit 0\n")
        self.write("rpm", "#!/bin/sh\nprintf '99\\n'\n")
        self.write("clear", "#!/bin/sh\nexit 0\n")
        self.write("systemctl", "#!/bin/sh\nexit 0\n")
        self.write("killall", "#!/bin/sh\nexit 0\n")
        self.write("restorecon", "#!/bin/sh\nexit 0\n")
        self.write("curl", CURL_STUB)
        self.write("apexshot", APEXSHOT_STUB)

    def env(self, **extra):
        environment = {
            "PATH": str(self.bin),
            "HOME": str(self.home),
            "XDG_STATE_HOME": str(self.state),
            "TMPDIR": str(self.scratch),
            "USER": "tester",
            "TERM": "dumb",
            "XDG_CURRENT_DESKTOP": "KDE",
            "APEXSHOT_TELEMETRY_URL": TELEMETRY_URL,
            "APEXSHOT_MIRROR_URL": "",
            "APEXSHOT_TEST_ASSET": ASSETS[self.distro],
            "APEXSHOT_TEST_TELEMETRY_LOG": str(self.telemetry_log),
            "APEXSHOT_TEST_PM_LOG": str(self.package_log),
            "APEXSHOT_TEST_PACKAGE_STARTED": str(self.package_started),
            "APEXSHOT_TEST_GUI_PID_FILE": str(self.gui_pid_file),
            "APEXSHOT_TEST_LAUNCH_ENV_FILE": str(self.launch_env_file),
            "APEXSHOT_TEST_DAEMON_ENV_FILE": str(self.daemon_env_file),
            "APEXSHOT_TEST_APP_ENV_FILE": str(self.app_env_file),
        }
        environment.update(extra)
        return environment

    def run(self, *, args=(), stdin=False, timeout=30, **extra):
        command = (
            ["bash", "-s", "--", *args]
            if stdin
            else ["bash", str(self.script), *args]
        )
        source = self.script.read_text() if stdin else None
        return subprocess.run(
            command,
            input=source,
            env=self.env(**extra),
            cwd=str(self.root),
            text=True,
            capture_output=True,
            timeout=timeout,
        )

    def start(self, *, args=(), **extra):
        self._stdout_handle = open(self.stdout_log, "w+")
        self._stderr_handle = open(self.stderr_log, "w+")
        return subprocess.Popen(
            ["bash", str(self.script), *args],
            env=self.env(**extra),
            cwd=str(self.root),
            text=True,
            stdout=self._stdout_handle,
            stderr=self._stderr_handle,
        )

    def start_stdin(self, *, args=(), **extra):
        self._stdout_handle = open(self.stdout_log, "w+")
        self._stderr_handle = open(self.stderr_log, "w+")
        process = subprocess.Popen(
            ["bash", "-s", "--", *args],
            env=self.env(**extra),
            cwd=str(self.root),
            text=True,
            stdin=subprocess.PIPE,
            stdout=self._stdout_handle,
            stderr=self._stderr_handle,
        )
        process.stdin.write(self.script.read_text())
        process.stdin.close()
        return process

    def output(self):
        text = ""
        for path in (self.stdout_log, self.stderr_log):
            if path.exists():
                text += path.read_text()
        return text

    def wait(self, process, timeout=30):
        process.wait(timeout=timeout)
        return process.returncode

    def events(self):
        if not self.telemetry_log.exists():
            return []
        events = []
        for line in self.telemetry_log.read_text().splitlines():
            if line.strip():
                events.append(json.loads(line))
        return events

    def wait_for_events(self, count, timeout=5):
        deadline = time.time() + timeout
        while time.time() < deadline:
            events = self.events()
            if len(events) >= count:
                time.sleep(0.1)
                return self.events()
            time.sleep(0.02)
        return self.events()

    def lock_path(self):
        return self.home / ".apexshot-install" / "install.lock"

    def package_calls(self):
        if not self.package_log.exists():
            return []
        return self.package_log.read_text().splitlines()

    def wait_for_package_start(self, timeout=10):
        deadline = time.time() + timeout
        while time.time() < deadline:
            if self.package_started.exists():
                return True
            time.sleep(0.02)
        return False


class InstallerTestCase(unittest.TestCase):
    def tearDown(self):
        leftovers = sorted(ROOT.parent.glob("apexshot-*-install.*"))
        self.assertEqual(leftovers, [], f"tests leaked temp dirs into the worktree: {leftovers}")

    def environment(self, distro):
        environment = InstallerEnvironment(distro)
        self.addCleanup(environment.close)
        return environment

    def assert_success_events(self, environment, events):
        names = [event["event"] for event in events]
        self.assertIn("install_started", names)
        self.assertIn("install_completed", names)
        self.assertIn("download_started", names)
        self.assertIn("download_completed", names)
        self.assertNotIn("install_failed", names)
        self.assertEqual(names.count("install_started"), 1)
        self.assertEqual(names.count("install_completed"), 1)
        attempt_ids = {event["attempt_id"] for event in events}
        self.assertEqual(len(attempt_ids), 1)
        attempt_id = attempt_ids.pop()
        self.assertRegex(
            attempt_id,
            r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
        )
        for event in events:
            self.assertEqual(event["attempt_id"], attempt_id)
            self.assertEqual(event["script"], f"{environment.distro}-install")
            self.assertRegex(event["status"], r"^[a-z0-9_]+$")
            if event["event"] in PACKAGE_EVENTS or event["event"] in LAUNCH_EVENTS:
                self.assertEqual(event["asset_type"], "")
                self.assertFalse(event["event"].startswith("download_"))
        self.assertLess(
            names.index("install_started"),
            names.index("install_completed"),
            "install_started must be reported before install_completed",
        )

    def assert_lock_file_private(self, environment):
        lock = environment.lock_path()
        self.assertTrue(lock.exists(), lock)
        self.assertEqual(lock.parent.stat().st_mode & 0o777, 0o700)
        self.assertEqual(lock.stat().st_mode & 0o777, 0o600)
        self.assertFalse(
            (environment.home / ".local" / "state" / "apexshot").exists(),
            "the guard must not create or reuse the user's apexshot data directory",
        )


class SuccessAndFailureTests(InstallerTestCase):
    def test_arch_install_with_optional_version_id(self):
        for release, expected in (
            ("ID=cachyos\nID_LIKE=arch\n", "cachyos"),
            ('ID=arch\nVERSION_ID=""\n', "arch"),
            ('ID=arch\nVERSION_ID="1.2"\n', "arch:1.2"),
        ):
            with self.subTest(release=release):
                environment = self.environment("arch")
                os_release = environment.root / "os-release"
                os_release.write_text(release)
                script = environment.script
                script.write_text(script.read_text().replace("/etc/os-release", str(os_release)))

                result = environment.run(stdin=True)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertTrue(environment.package_calls())
                events = environment.wait_for_events(5)
                self.assert_success_events(environment, events)
                self.assertEqual({event["distro"] for event in events}, {expected})

    def test_each_installer_reports_success_and_a_no_display_launch(self):
        for distro in INSTALLERS:
            with self.subTest(distro=distro):
                environment = self.environment(distro)
                result = environment.run(
                    APEXSHOT_TEST_PACKAGE_STDERR="APEXSHOT-STDERR-AFTER-LOCK"
                )
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn("APEXSHOT-STDERR-AFTER-LOCK", result.stderr)
                events = environment.wait_for_events(5)
                self.assert_success_events(environment, events)
                names = [event["event"] for event in events]
                self.assertIn("launch_skipped", names)
                skipped = [
                    event for event in events if event["event"] == "launch_skipped"
                ]
                self.assertEqual(skipped[-1]["status"], "no_display")
                self.assertTrue(environment.package_calls(), "package manager was not used")
                self.assert_lock_file_private(environment)

    def test_each_installer_reports_package_failure_with_phase_and_exit(self):
        for distro in INSTALLERS:
            with self.subTest(distro=distro):
                environment = self.environment(distro)
                result = environment.run(
                    APEXSHOT_TEST_FAIL_PACKAGE="1",
                    APEXSHOT_TEST_PACKAGE_STDERR="APEXSHOT-STDERR-AFTER-LOCK",
                )
                self.assertEqual(result.returncode, 7, result.stdout + result.stderr)
                self.assertIn("APEXSHOT-STDERR-AFTER-LOCK", result.stderr)
                events = environment.wait_for_events(4)
                names = [event["event"] for event in events]
                self.assertIn("install_started", names)
                self.assertIn("install_failed", names)
                self.assertNotIn("install_completed", names)
                self.assertFalse(LAUNCH_EVENTS & set(names))
                failed = [event for event in events if event["event"] == "install_failed"]
                self.assertEqual(failed[-1]["status"], "package_exit_7")
                self.assertEqual(list(environment.scratch.iterdir()), [])

    def test_each_installer_skips_a_satisfied_install_without_new_install_events(self):
        for distro in INSTALLERS:
            with self.subTest(distro=distro):
                environment = self.environment(distro)
                result = environment.run(APEXSHOT_TEST_INSTALLED_VERSION="9.9.9")
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                events = environment.wait_for_events(2)
                names = [event["event"] for event in events]
                self.assertEqual(sorted(names), ["install_completed", "launch_skipped"])
                by_name = {event["event"]: event for event in events}
                self.assertEqual(by_name["install_completed"]["status"], "already_installed")
                self.assertEqual(by_name["launch_skipped"]["status"], "no_display")
                self.assertFalse({"download_started", "download_completed"} & set(names))
                self.assertFalse(environment.package_calls(), environment.package_calls())

    def test_each_installer_honours_telemetry_opt_out(self):
        for distro in INSTALLERS:
            with self.subTest(distro=distro):
                environment = self.environment(distro)
                result = environment.run(APEXSHOT_TELEMETRY="0")
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(environment.events(), [])
                self.assertTrue(environment.package_calls())

    def test_download_failure_is_reported_as_a_failed_attempt(self):
        for distro in INSTALLERS:
            with self.subTest(distro=distro):
                environment = self.environment(distro)
                result = environment.run(APEXSHOT_TEST_FAIL_DOWNLOAD="1")
                self.assertEqual(result.returncode, 22, result.stdout + result.stderr)
                events = environment.wait_for_events(4)
                names = [event["event"] for event in events]
                self.assertIn("download_failed", names)
                self.assertIn("install_failed", names)
                failed = [event for event in events if event["event"] == "install_failed"]
                self.assertEqual(failed[-1]["status"], "download_exit_22")


class ConcurrencyTests(InstallerTestCase):
    def test_each_installer_rejects_a_second_run_and_allows_a_retry(self):
        for distro in INSTALLERS:
            with self.subTest(distro=distro):
                environment = self.environment(distro)
                first = environment.start(
                    APEXSHOT_TEST_BLOCK_PACKAGE=str(environment.package_release)
                )
                self.assertTrue(
                    environment.wait_for_package_start(),
                    "first installer never reached the package stage",
                )
                second = environment.run()
                self.assertEqual(second.returncode, 1, second.stdout + second.stderr)
                self.assertIn("already running", second.stdout + second.stderr)

                environment.package_release.touch()
                self.assertEqual(environment.wait(first), 0, environment.output())
                first_events = environment.wait_for_events(5)
                first_attempt = first_events[0]["attempt_id"]
                self.assert_success_events(environment, first_events)

                environment.package_started.unlink(missing_ok=True)
                retry = environment.run()
                self.assertEqual(retry.returncode, 0, retry.stdout + retry.stderr)
                retry_events = environment.wait_for_events(10)
                retry_attempts = {
                    event["attempt_id"]
                    for event in retry_events
                    if event["attempt_id"] != first_attempt
                }
                self.assertEqual(len(retry_attempts), 1)

    def test_the_same_lock_guards_two_different_distro_scripts(self):
        environment = self.environment("ubuntu")
        first = environment.start(
            APEXSHOT_TEST_BLOCK_PACKAGE=str(environment.package_release)
        )
        self.assertTrue(environment.wait_for_package_start())
        events_before = len(environment.events())
        second = subprocess.run(
            ["bash", str(INSTALLERS["arch"]), "--force"],
            env=environment.env(),
            cwd=str(environment.root),
            text=True,
            capture_output=True,
            timeout=20,
        )
        self.assertEqual(second.returncode, 1, second.stdout + second.stderr)
        self.assertIn("already running", second.stdout + second.stderr)
        self.assertEqual(len(environment.events()), events_before)
        environment.package_release.touch()
        self.assertEqual(environment.wait(first), 0)

    def test_termination_reports_failure_and_releases_the_lock(self):
        environment = self.environment("ubuntu")
        process = environment.start(
            APEXSHOT_TEST_BLOCK_PACKAGE=str(environment.package_release)
        )
        self.assertTrue(environment.wait_for_package_start())
        process.send_signal(signal.SIGTERM)
        self.assertEqual(environment.wait(process, timeout=20), 143)
        events = environment.wait_for_events(4)
        failed = [event for event in events if event["event"] == "install_failed"]
        self.assertTrue(failed)
        self.assertEqual(failed[-1]["status"], "package_exit_143")

        lock = environment.lock_path()
        acquired = subprocess.run(
            [shutil.which("flock"), "-n", str(lock), "true"],
            text=True,
            capture_output=True,
            timeout=10,
        )
        self.assertEqual(acquired.returncode, 0, acquired.stderr)
        environment.package_release.touch()

    def test_a_killed_installer_does_not_leave_a_stale_lock(self):
        environment = self.environment("ubuntu")
        first = environment.start(
            APEXSHOT_TEST_BLOCK_PACKAGE=str(environment.package_release)
        )
        self.assertTrue(environment.wait_for_package_start())
        first.kill()
        self.assertEqual(environment.wait(first), -signal.SIGKILL)
        retry = environment.run(APEXSHOT_TEST_INSTALLED_VERSION="9.9.9")
        self.assertEqual(retry.returncode, 0, retry.stdout + retry.stderr)
        self.assertNotIn("already running", retry.stdout + retry.stderr)
        environment.package_release.touch()

    def test_a_stdin_pipe_run_holds_the_same_lock(self):
        environment = self.environment("ubuntu")
        first = environment.start_stdin(
            APEXSHOT_TEST_BLOCK_PACKAGE=str(environment.package_release)
        )
        self.assertTrue(environment.wait_for_package_start())
        second = environment.run()
        self.assertEqual(second.returncode, 1, second.stdout + second.stderr)
        self.assertIn("already running", second.stdout + second.stderr)
        environment.package_release.touch()
        self.assertEqual(environment.wait(first), 0, environment.output())
        self.assertTrue(environment.lock_path().exists())

    def test_wrong_distro_handoff_locks_only_in_the_target_script(self):
        for source, target, drop in (
            ("arch", "ubuntu", "pacman"),
            ("ubuntu", "arch", "apt"),
        ):
            with self.subTest(source=source, target=target):
                environment = self.environment(source)
                environment.add_script(target)
                (environment.bin / drop).unlink()
                result = environment.run(APEXSHOT_TEST_INSTALLED_VERSION="9.9.9")
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                events = environment.wait_for_events(2)
                self.assertEqual(
                    [event["script"] for event in events],
                    [f"{target}-install", f"{target}-install"],
                )
                self.assertEqual(
                    [event["event"] for event in events],
                    ["install_completed", "launch_skipped"],
                )
                self.assertFalse(environment.package_calls())

    def test_missing_flock_fails_closed_with_instructions(self):
        environment = self.environment("ubuntu")
        (environment.bin / "flock").unlink()
        result = environment.run()
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        output = result.stdout + result.stderr
        self.assertIn("flock is not installed", output)
        self.assertIn("install util-linux", output)
        self.assertFalse(environment.package_calls())
        self.assertFalse(environment.lock_path().exists())

    def test_unsafe_guard_path_fails_closed_with_instructions(self):
        environment = self.environment("ubuntu")
        (environment.home / ".apexshot-install").write_text("not a directory")
        result = environment.run()
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("is not a directory", result.stdout)
        self.assertIn("remove it", result.stdout)
        self.assertFalse(environment.package_calls())

    def test_lock_setup_failure_fails_closed(self):
        environment = self.environment("ubuntu")
        home_file = environment.root / "home-file"
        home_file.write_text("not a directory")
        result = environment.run(HOME=str(home_file))
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("could not create", result.stdout)
        self.assertIn("writable", result.stdout)
        self.assertFalse(environment.package_calls())

    def run_lock_helper(self, environment, lock_file):
        script = INSTALLERS["ubuntu"].read_text().replace('\nmain "$@"\n', "\n")
        harness = environment.root / "lock-helper.sh"
        harness.write_text(script + '\nlock_holder_helper "$1"\n')
        return subprocess.run(
            ["bash", str(harness), str(lock_file)],
            env=environment.env(),
            cwd=str(environment.root),
            stdin=subprocess.DEVNULL,
            text=True,
            capture_output=True,
            timeout=10,
        )

    def test_lock_helper_creates_a_private_guard_as_the_user(self):
        environment = self.environment("ubuntu")
        lock = environment.home / "guard" / "install.lock"
        result = self.run_lock_helper(environment, lock)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), "locked")
        self.assertEqual(lock.parent.stat().st_mode & 0o777, 0o700)
        self.assertEqual(lock.stat().st_mode & 0o777, 0o600)

    def test_lock_helper_rejects_a_symlinked_guard_without_touching_its_target(self):
        environment = self.environment("ubuntu")
        outside = environment.root / "outside"
        outside.mkdir()
        (environment.home / ".apexshot-install").symlink_to(
            outside, target_is_directory=True
        )
        result = self.run_lock_helper(
            environment, environment.home / ".apexshot-install" / "install.lock"
        )
        self.assertEqual(result.returncode, 3, result.stderr)
        self.assertEqual(result.stdout.strip(), "unsafe:symlink-dir")
        self.assertEqual(list(outside.iterdir()), [])

    def test_lock_helper_does_not_chmod_an_existing_guard(self):
        environment = self.environment("ubuntu")
        guard = environment.home / ".apexshot-install"
        guard.mkdir(mode=0o755)
        guard.chmod(0o755)
        result = self.run_lock_helper(environment, guard / "install.lock")
        self.assertEqual(result.returncode, 3, result.stderr)
        self.assertEqual(result.stdout.strip(), "unsafe:mode")
        self.assertEqual(guard.stat().st_mode & 0o777, 0o755)

    def test_lock_directory_ignores_xdg_state_home(self):
        environment = self.environment("fedora")
        custom_state = environment.root / "custom-state"
        custom_state.mkdir()
        result = environment.run(
            APEXSHOT_TEST_INSTALLED_VERSION="9.9.9",
            XDG_STATE_HOME=str(custom_state),
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue(environment.lock_path().exists())
        self.assertFalse((custom_state / "apexshot").exists())

    def test_lock_directory_resolution_is_home_scoped(self):
        script = INSTALLERS["fedora"].read_text().replace('\nmain "$@"\n', "\n")
        with tempfile.TemporaryDirectory(prefix="apexshot-lock-resolve-") as temporary:
            harness = Path(temporary) / "harness.sh"
            harness.write_text(
                script
                + '\nprintf "normal=%s\\n" "$(install_lock_dir_for /home/tester)"\n'
                + 'printf "sudo=%s\\n" "$(install_lock_dir_for /home/tester)"\n'
            )
            outputs = []
            for state in ("one", "two"):
                result = subprocess.run(
                    ["bash", str(harness)],
                    env=dict(os.environ, XDG_STATE_HOME=str(Path(temporary) / state)),
                    cwd=temporary,
                    text=True,
                    capture_output=True,
                    timeout=10,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                outputs.append(result.stdout)
            self.assertEqual(outputs[0], outputs[1])
            self.assertEqual(
                outputs[0].splitlines(),
                [
                    "normal=/home/tester/.apexshot-install",
                    "sudo=/home/tester/.apexshot-install",
                ],
            )


class LaunchTests(InstallerTestCase):
    def test_launch_request_is_honest_and_the_gui_child_does_not_hold_the_lock(self):
        environment = self.environment("ubuntu")
        environment.telemetry_hold.touch()
        result = environment.run(
            DISPLAY=":99",
            APEXSHOT_TEST_INSTALLED_VERSION="9.9.8",
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertNotIn("window that opened", result.stdout)
        self.assertNotIn("setup window opened", result.stdout)
        events = environment.wait_for_events(5)
        names = [event["event"] for event in events]
        self.assertIn("launch_requested", names)
        requested = [
            event for event in events if event["event"] == "launch_requested"
        ]
        self.assertEqual(requested[-1]["status"], "requested")

        deadline = time.time() + 5
        pids = []
        while time.time() < deadline:
            if environment.gui_pid_file.exists():
                pids = [
                    int(line)
                    for line in environment.gui_pid_file.read_text().splitlines()
                    if line.strip()
                ]
                if pids:
                    break
            time.sleep(0.02)
        self.assertTrue(pids, "the mock GUI was never started")
        self.assertTrue(any(_alive(pid) for pid in pids), pids)
        launch_lines = environment.launch_env_file.read_text().splitlines()
        self.assertTrue(launch_lines, "the GUI did not receive a launch context")
        attempt_id = requested[-1]["attempt_id"]
        self.assertEqual(launch_lines[-1], f"{attempt_id}|ubuntu-install|v9.9.9")
        for value in launch_lines[-1].split("|"):
            self.assertNotIn("/", value)
        daemon_lines = environment.daemon_env_file.read_text().splitlines()
        self.assertTrue(daemon_lines, "the daemon invocation was not observed")
        self.assertEqual(daemon_lines[-1], "||")

        lock = environment.lock_path()
        acquired = subprocess.run(
            [shutil.which("flock"), "-n", str(lock), "true"],
            text=True,
            capture_output=True,
            timeout=10,
        )
        self.assertEqual(
            acquired.returncode,
            0,
            "a detached GUI or telemetry child kept the install lock",
        )
        environment.telemetry_hold.unlink(missing_ok=True)
        for pid in pids:
            _terminate(pid)

    def test_disabled_telemetry_passes_no_attempt_context_to_the_app(self):
        environment = self.environment("ubuntu")
        result = environment.run(
            DISPLAY=":99",
            APEXSHOT_TEST_INSTALLED_VERSION="9.9.8",
            APEXSHOT_TELEMETRY="0",
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        launch_lines = environment.launch_env_file.read_text().splitlines()
        self.assertEqual(launch_lines[-1], "||")
        app_lines = environment.app_env_file.read_text().splitlines()
        self.assertEqual(app_lines[-1], f"0|{TELEMETRY_URL}")
        if environment.telemetry_log.exists():
            self.assertEqual(environment.telemetry_log.read_text(), "")
        pids = [
            int(line)
            for line in environment.gui_pid_file.read_text().splitlines()
            if line.strip()
        ]
        for pid in pids:
            _terminate(pid)

    def test_endpoint_override_reaches_the_app(self):
        environment = self.environment("ubuntu")
        override = "https://override.invalid/api/download-telemetry"
        result = environment.run(
            DISPLAY=":99",
            APEXSHOT_TEST_INSTALLED_VERSION="9.9.8",
            APEXSHOT_TELEMETRY_URL=override,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        app_lines = environment.app_env_file.read_text().splitlines()
        self.assertEqual(app_lines[-1], f"__unset__|{override}")
        pids = [
            int(line)
            for line in environment.gui_pid_file.read_text().splitlines()
            if line.strip()
        ]
        for pid in pids:
            _terminate(pid)

    def test_immediate_gui_spawn_failure_is_reported(self):
        environment = self.environment("fedora")
        result = environment.run(
            DISPLAY=":99",
            APEXSHOT_TEST_INSTALLED_VERSION="9.9.8",
            APEXSHOT_TEST_GUI_FAIL="1",
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        events = environment.wait_for_events(5)
        failed = [event for event in events if event["event"] == "launch_failed"]
        self.assertTrue(failed, events)
        self.assertEqual(failed[-1]["status"], "launch_exit_9")
        self.assertIn("graphical launch could not start", result.stdout)


class PipeTests(InstallerTestCase):
    def test_each_installer_runs_from_stdin_without_a_script_path(self):
        for distro in INSTALLERS:
            with self.subTest(distro=distro):
                environment = self.environment(distro)
                result = environment.run(
                    stdin=True,
                    APEXSHOT_TEST_INSTALLED_VERSION="9.9.9",
                )
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                events = environment.wait_for_events(2)
                names = [event["event"] for event in events]
                self.assertIn("install_completed", names)
                self.assertIn("launch_skipped", names)
                self.assertFalse(environment.package_calls())


def _alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def _terminate(pid: int):
    try:
        os.kill(pid, signal.SIGTERM)
    except ProcessLookupError:
        return


if __name__ == "__main__":
    unittest.main()
