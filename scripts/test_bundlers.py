"""Release-layout tests for the macOS, Linux, and Windows bundlers.

Covers updater tar.gz and SHA256SUMS lines, macOS plist generation, symlink
rejection, the Linux desktop entry, the Windows zip/.ico layout, and the
release workflow's publish artifact names.
"""

from __future__ import annotations

import importlib.util
import os
import pathlib
import plistlib
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile


REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
MACOS_SCRIPT = REPO_ROOT / "scripts" / "bundle-macos.py"
LINUX_SCRIPT = REPO_ROOT / "scripts" / "bundle-linux.py"
WINDOWS_SCRIPT = REPO_ROOT / "scripts" / "bundle-windows.py"
LINUX_INSTALL_SCRIPT = REPO_ROOT / "packaging" / "install-linux.sh"
LINUX_UNINSTALL_SCRIPT = REPO_ROOT / "packaging" / "uninstall-linux.sh"
WINDOWS_INSTALL_SCRIPT = REPO_ROOT / "packaging" / "install-windows.ps1"
WINDOWS_UNINSTALL_SCRIPT = REPO_ROOT / "packaging" / "uninstall-windows.ps1"
ICON_SIZES = (64, 128, 256, 512, 1024)


def _load(path: pathlib.Path, name: str):
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Could not load {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _run(script: pathlib.Path, args: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(script), *args],
        capture_output=True,
        text=True,
        check=False,
    )


def _fake_binary(path: pathlib.Path, label: str) -> None:
    path.write_text(f"#!/bin/sh\necho {label}\n", encoding="utf-8")
    os.chmod(path, 0o755)


def _version() -> str:
    module = _load(REPO_ROOT / "scripts" / "release_common.py", "release_common_under_test")
    return module.cargo_version(REPO_ROOT)


def _assert_sums(testcase: unittest.TestCase, sums: pathlib.Path, artifacts: list[pathlib.Path]) -> None:
    text = sums.read_text(encoding="ascii")
    lines = [line for line in text.split("\n") if line]
    testcase.assertEqual([line[66:] for line in lines], [path.name for path in artifacts])
    for line, artifact in zip(lines, artifacts):
        testcase.assertEqual(len(line[:64]), 64)
        testcase.assertTrue(all(char in "0123456789abcdef" for char in line[:64]))
        testcase.assertEqual(line[64:66], "  ")
        testcase.assertEqual(line[66:], artifact.name)
        testcase.assertNotIn("..", artifact.name)
    checked = subprocess.run(
        ["shasum", "-a", "256", "-c", sums.name],
        cwd=sums.parent,
        capture_output=True,
        text=True,
        check=False,
    )
    testcase.assertEqual(checked.returncode, 0, checked.stderr)


def _assert_ico(testcase: unittest.TestCase, data: bytes) -> None:
    testcase.assertGreaterEqual(len(data), 6 + 16)
    reserved, kind, count = struct.unpack_from("<HHH", data)
    testcase.assertEqual((reserved, kind, count), (0, 1, 5))
    widths = []
    for index in range(count):
        entry = data[6 + 16 * index : 22 + 16 * index]
        width, _height, _colors, _reserved, _planes, _bits, _size, offset = struct.unpack("<BBBBHHII", entry)
        widths.append(256 if width == 0 else width)
        testcase.assertTrue(data[offset : offset + 8].startswith(b"\x89PNG\r\n\x1a\n"))
    testcase.assertEqual(widths, [16, 32, 64, 128, 256])


class MacosReleaseTests(unittest.TestCase):
    def test_archive_checksums_and_plist(self) -> None:
        version = _version()
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            desktop = root / "trogdor-desktop"
            cli = root / "trogdor"
            _fake_binary(desktop, "desktop")
            _fake_binary(cli, "cli")
            app = root / "Trogdor.app"
            archive = root / f"trogdor-{version}-macos-arm64.tar.gz"
            sums = root / "SHA256SUMS"
            proc = _run(
                MACOS_SCRIPT,
                [
                    "--binary",
                    str(desktop),
                    "--cli",
                    str(cli),
                    "--output",
                    str(app),
                    "--archive",
                    str(archive),
                    "--checksums",
                    str(sums),
                ],
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            plist = plistlib.loads((app / "Contents" / "Info.plist").read_bytes())
            self.assertEqual(plist["CFBundleIdentifier"], "dev.trogdor.desktop")
            self.assertEqual(plist["CFBundleExecutable"], "trogdor-desktop")
            self.assertFalse(plist["LSUIElement"])
            _assert_sums(self, sums, [archive])
            with tarfile.open(archive, "r:gz") as tar:
                names = tar.getnames()
                self.assertIn("Trogdor.app", names)
                self.assertIn("Trogdor.app/Contents/Info.plist", names)
                self.assertIn("Trogdor.app/Contents/MacOS/trogdor-desktop", names)
                self.assertIn("Trogdor.app/Contents/MacOS/trogdor", names)
                for member in tar.getmembers():
                    self.assertFalse(member.issym() or member.islnk())
                    self.assertTrue(member.isdir() or member.isfile())
                    self.assertTrue(
                        member.name == "Trogdor.app" or member.name.startswith("Trogdor.app/")
                    )
                    self.assertNotIn("..", member.name)
                extracted = tar.extractfile("Trogdor.app/Contents/Info.plist")
                self.assertIsNotNone(extracted)
                assert extracted is not None
                archived = plistlib.loads(extracted.read())
            self.assertEqual(archived["CFBundleIdentifier"], "dev.trogdor.desktop")

    def test_rc_bundle_keeps_full_version_and_numeric_apple_metadata(self) -> None:
        module = _load(MACOS_SCRIPT, "bundle_macos_rc_test")
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "Cargo.toml").write_text('[package]\nversion = "0.2.0-rc.10"\n')
            icon = root / "assets/brand/options/02-burninator-ink/icon-1024.png"
            icon.parent.mkdir(parents=True)
            icon.write_bytes((REPO_ROOT / "assets/brand/options/02-burninator-ink/icon-1024.png").read_bytes())
            binary = root / "desktop"
            _fake_binary(binary, "fixture")
            app = module.build_bundle(root, binary, root / "Trogdor.app", None, False)
            info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
            self.assertEqual(info["CFBundleShortVersionString"], "0.2.0")
            self.assertRegex(info["CFBundleVersion"], r"^[1-9][0-9]*$")
            self.assertEqual(info["TrogdorVersion"], "0.2.0-rc.10")
            archive = root / "trogdor-0.2.0-rc.10-macos-arm64.tar.gz"
            module.write_release_archive(app, archive, "0.2.0-rc.10")
            with tarfile.open(archive) as packed:
                self.assertIn("Trogdor.app/Contents/Info.plist", packed.getnames())

    def test_archive_rejects_symlink_and_unsafe_name(self) -> None:
        version = _version()
        module = _load(MACOS_SCRIPT, "bundle_macos_under_test")
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            desktop = root / "trogdor-desktop"
            _fake_binary(desktop, "desktop")
            app = root / "Trogdor.app"
            archive = root / f"trogdor-{version}-macos-arm64.tar.gz"
            proc = _run(
                MACOS_SCRIPT,
                ["--binary", str(desktop), "--output", str(app), "--archive", str(archive)],
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            planted = app / "Contents" / "MacOS" / "linked"
            os.symlink(app / "Contents" / "MacOS" / "trogdor-desktop", planted)
            with self.assertRaises(RuntimeError) as raised:
                module.write_release_archive(app, archive, version)
            self.assertIn("symbolic link", str(raised.exception))

            rejected = _run(
                MACOS_SCRIPT,
                [
                    "--binary",
                    str(desktop),
                    "--output",
                    str(app),
                    "--archive",
                    str(root / "trogdor-..-macos-arm64.tar.gz"),
                ],
            )
            self.assertNotEqual(rejected.returncode, 0)
            self.assertIn("trogdor-", rejected.stderr)
            self.assertFalse((root / "trogdor-..-macos-arm64.tar.gz").exists())

    def test_dmg_stages_applications_symlink_and_keeps_app_symlink_free(self) -> None:
        version = _version()
        module = _load(MACOS_SCRIPT, "bundle_macos_dmg_test")
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            desktop = root / "trogdor-desktop"
            cli = root / "trogdor"
            _fake_binary(desktop, "desktop")
            _fake_binary(cli, "cli")
            app = module.build_bundle(REPO_ROOT, desktop, root / "Trogdor.app", cli, False)
            dmg = root / f"Trogdor-{version}-macos-arm64.dmg"

            calls: list[list[str]] = []
            observed_link_target: list[str] = []

            def fake_run_command(cmd: list[str]) -> None:
                calls.append(list(cmd))
                if cmd[0] == "ditto":
                    shutil.copytree(cmd[1], cmd[2], symlinks=False)
                elif cmd[0] == "hdiutil":
                    stage_dir = pathlib.Path(cmd[cmd.index("-srcfolder") + 1])
                    apps_link = stage_dir / "Applications"
                    self.assertTrue(apps_link.is_symlink())
                    observed_link_target.append(os.readlink(apps_link))
                    self.assertTrue((stage_dir / "Trogdor.app" / "Contents" / "Info.plist").is_file())
                    module.reject_bundle_symlinks(stage_dir / "Trogdor.app")
                    pathlib.Path(cmd[-1]).write_bytes(b"fake-dmg")

            original = module.run_command
            module.run_command = fake_run_command
            try:
                module.write_dmg(app, dmg)
            finally:
                module.run_command = original

            self.assertEqual(observed_link_target, ["/Applications"])
            self.assertEqual(len(calls), 2)
            self.assertEqual(calls[0][0], "ditto")
            self.assertEqual(calls[1][:4], ["hdiutil", "create", "-volname", "Trogdor"])
            self.assertIn("UDZO", calls[1])
            self.assertIn(".partial.", pathlib.Path(calls[1][-1]).name)
            self.assertTrue(dmg.is_file())
            self.assertFalse(pathlib.Path(calls[1][-1]).exists())

            if sys.platform == "darwin" and shutil.which("hdiutil") and shutil.which("ditto"):
                real_dmg = root / f"Trogdor-{version}-macos-x86_64.dmg"
                module.write_dmg(app, real_dmg)
                mount = root / "mnt"
                mount.mkdir()
                attached = subprocess.run(
                    ["hdiutil", "attach", "-nobrowse", "-readonly", "-mountpoint", str(mount), str(real_dmg)],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                try:
                    self.assertEqual(attached.returncode, 0, attached.stderr)
                    self.assertTrue((mount / "Trogdor.app" / "Contents" / "Info.plist").is_file())
                    module.reject_bundle_symlinks(mount / "Trogdor.app")
                    apps_link = mount / "Applications"
                    self.assertTrue(apps_link.is_symlink())
                    self.assertEqual(os.readlink(apps_link), "/Applications")
                finally:
                    subprocess.run(["hdiutil", "detach", str(mount)], capture_output=True, check=False)

            planted = app / "Contents" / "MacOS" / "linked"
            os.symlink(app / "Contents" / "MacOS" / "trogdor-desktop", planted)
            with self.assertRaises(RuntimeError) as raised:
                module.write_dmg(app, dmg)
            self.assertIn("symbolic link", str(raised.exception))
            with self.assertRaises(RuntimeError) as raised_install:
                module.install_bundle(app, root / "home", root / "legacy", None)
            self.assertIn("symbolic link", str(raised_install.exception))


class LinuxReleaseTests(unittest.TestCase):
    def test_archive_layout_cli_desktop_entry_and_checksums(self) -> None:
        version = _version()
        module = _load(LINUX_SCRIPT, "bundle_linux_under_test")
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            desktop = root / "trogdor-desktop"
            cli = root / "trogdor"
            _fake_binary(desktop, "desktop-bytes")
            _fake_binary(cli, "cli-bytes")
            prefix = root / "prefix"
            archive = root / f"trogdor-{version}-linux-x86_64.tar.gz"
            sums = root / "SHA256SUMS"
            proc = _run(
                LINUX_SCRIPT,
                [
                    "--binary",
                    str(desktop),
                    "--cli",
                    str(cli),
                    "--prefix",
                    str(prefix),
                    "--exec-path",
                    "trogdor-desktop",
                    "--archive",
                    str(archive),
                    "--checksums",
                    str(sums),
                ],
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertTrue((prefix / "bin" / "trogdor-desktop").is_file())
            self.assertTrue((prefix / "bin" / "trogdor").is_file())
            _assert_sums(self, sums, [archive])
            with tarfile.open(archive, "r:gz") as tar:
                names = tar.getnames()
                self.assertIn("install.sh", names)
                self.assertIn("uninstall.sh", names)
                self.assertIn("bin/trogdor-desktop", names)
                self.assertIn("bin/trogdor", names)
                self.assertIn("share/applications/dev.trogdor.Trogdor.desktop", names)
                for size in ICON_SIZES:
                    self.assertIn(f"share/icons/hicolor/{size}x{size}/apps/dev.trogdor.Trogdor.png", names)
                for member in tar.getmembers():
                    self.assertFalse(member.issym() or member.islnk())
                    self.assertTrue(member.isdir() or member.isfile())
                    self.assertNotIn("..", member.name)
                    self.assertFalse(member.name.startswith("/"))
                install_member = tar.getmember("install.sh")
                uninstall_member = tar.getmember("uninstall.sh")
                desktop_member = tar.getmember("bin/trogdor-desktop")
                cli_member = tar.getmember("bin/trogdor")
                self.assertTrue(install_member.mode & stat.S_IXUSR)
                self.assertTrue(uninstall_member.mode & stat.S_IXUSR)
                self.assertTrue(desktop_member.mode & stat.S_IXUSR)
                self.assertTrue(cli_member.mode & stat.S_IXUSR)
                extracted_install = tar.extractfile("install.sh")
                extracted_uninstall = tar.extractfile("uninstall.sh")
                self.assertIsNotNone(extracted_install)
                self.assertIsNotNone(extracted_uninstall)
                assert extracted_install is not None and extracted_uninstall is not None
                self.assertEqual(extracted_install.read(), LINUX_INSTALL_SCRIPT.read_bytes())
                self.assertEqual(extracted_uninstall.read(), LINUX_UNINSTALL_SCRIPT.read_bytes())
                entry = tar.extractfile("share/applications/dev.trogdor.Trogdor.desktop")
                self.assertIsNotNone(entry)
                assert entry is not None
                text = entry.read().decode("utf-8")
                icon = tar.extractfile("share/icons/hicolor/128x128/apps/dev.trogdor.Trogdor.png")
                self.assertIsNotNone(icon)
                assert icon is not None
                width, height, _rgba = module.decode_png_rgba(icon.read())
            self.assertTrue(text.startswith("[Desktop Entry]\n"))
            self.assertIn("Name=Trogdor\n", text)
            self.assertIn("Icon=dev.trogdor.Trogdor\n", text)
            self.assertIn("StartupWMClass=dev.trogdor.Trogdor\n", text)
            self.assertIn("Exec=trogdor-desktop\n", text)
            self.assertEqual((width, height), (128, 128))
            self.assertEqual((prefix / "bin" / "trogdor-desktop").read_text(encoding="utf-8"), desktop.read_text(encoding="utf-8"))
            self.assertEqual((prefix / "bin" / "trogdor").read_text(encoding="utf-8"), cli.read_text(encoding="utf-8"))

    def test_install_without_cli_keeps_absolute_exec(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            desktop = root / "trogdor-desktop"
            _fake_binary(desktop, "desktop")
            prefix = root / "prefix"
            proc = _run(LINUX_SCRIPT, ["--binary", str(desktop), "--prefix", str(prefix)])
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertFalse((prefix / "bin" / "trogdor").exists())
            entry = (prefix / "share" / "applications" / "dev.trogdor.Trogdor.desktop").read_text(encoding="utf-8")
            installed = (prefix / "bin" / "trogdor-desktop").resolve()
            self.assertIn(f"Exec={installed}\n", entry)
            self.assertIn("StartupWMClass=dev.trogdor.Trogdor\n", entry)
            for size in ICON_SIZES:
                icon = prefix / "share" / "icons" / "hicolor" / f"{size}x{size}" / "apps" / "dev.trogdor.Trogdor.png"
                self.assertTrue(icon.is_file())
                self.assertTrue(icon.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"))

    def test_rejects_symlink_binary_bad_names_and_archive_symlink(self) -> None:
        version = _version()
        module = _load(LINUX_SCRIPT, "bundle_linux_symlink_under_test")
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            desktop = root / "trogdor-desktop"
            _fake_binary(desktop, "desktop")
            linked = root / "linked-desktop"
            os.symlink(desktop, linked)
            prefix = root / "prefix"
            proc = _run(LINUX_SCRIPT, ["--binary", str(linked), "--prefix", str(prefix)])
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("symbolic link", proc.stderr)
            self.assertFalse((prefix / "bin" / "trogdor-desktop").exists())

            bad = _run(
                LINUX_SCRIPT,
                [
                    "--binary",
                    str(desktop),
                    "--prefix",
                    str(prefix),
                    "--archive",
                    str(root / "Trogdor-linux.tar.gz"),
                ],
            )
            self.assertNotEqual(bad.returncode, 0)
            self.assertIn("trogdor-", bad.stderr)
            self.assertFalse((prefix / "share" / "applications" / "dev.trogdor.Trogdor.desktop").exists())

            missing_sums = _run(
                LINUX_SCRIPT,
                [
                    "--binary",
                    str(desktop),
                    "--prefix",
                    str(prefix),
                    "--checksums",
                    str(root / "SHA256SUMS"),
                ],
            )
            self.assertNotEqual(missing_sums.returncode, 0)
            self.assertIn("--checksums requires --archive", missing_sums.stderr)

            archive = root / f"trogdor-{version}-linux-arm64.tar.gz"
            built = _run(LINUX_SCRIPT, ["--binary", str(desktop), "--prefix", str(prefix)])
            self.assertEqual(built.returncode, 0, built.stderr)
            icon = prefix / "share" / "icons" / "hicolor" / "64x64" / "apps" / "dev.trogdor.Trogdor.png"
            icon.unlink()
            os.symlink(prefix / "bin" / "trogdor-desktop", icon)
            with self.assertRaises(RuntimeError) as raised:
                module.write_release_archive(prefix, archive, version, include_cli=False)
            self.assertIn("symbolic link", str(raised.exception))
            self.assertFalse(archive.exists())

    def test_linux_installer_scripts_syntax_and_roundtrip_smoke(self) -> None:
        version = _version()
        for script in (LINUX_INSTALL_SCRIPT, LINUX_UNINSTALL_SCRIPT):
            self.assertTrue(script.is_file() and not script.is_symlink(), str(script))
            self.assertTrue(script.stat().st_mode & stat.S_IXUSR, f"Expected executable bit on {script}")
            for shell in ("sh", "bash"):
                checked = subprocess.run(
                    [shell, "-n", str(script)],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(checked.returncode, 0, f"{shell} -n {script}: {checked.stderr}")

        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            desktop = root / "trogdor-desktop"
            cli = root / "trogdor"
            _fake_binary(desktop, "desktop-bytes")
            _fake_binary(cli, "cli-bytes")
            stage = root / "stage"
            archive = root / f"trogdor-{version}-linux-x86_64.tar.gz"
            built = _run(
                LINUX_SCRIPT,
                [
                    "--binary",
                    str(desktop),
                    "--cli",
                    str(cli),
                    "--prefix",
                    str(stage),
                    "--exec-path",
                    "trogdor-desktop",
                    "--archive",
                    str(archive),
                ],
            )
            self.assertEqual(built.returncode, 0, built.stderr)

            extracted = root / "unpacked"
            extracted.mkdir()
            with tarfile.open(archive, "r:gz") as tar:
                tar.extractall(extracted)

            home = root / "home"
            home.mkdir()
            bashrc = home / ".bashrc"
            # Intentionally omit trailing newline to test newline handling.
            bashrc.write_text("export EXISTING_VAR=1", encoding="utf-8")
            user_data = home / ".local" / "share" / "trogdor"
            user_data.mkdir(parents=True)
            (user_data / "state.sqlite3").write_text("keep-me", encoding="utf-8")

            env = {
                "HOME": str(home),
                "PATH": "/usr/bin:/bin",
                "SHELL": "/bin/bash",
            }
            install_cmd = [str(extracted / "install.sh")]
            res = subprocess.run(install_cmd, env=env, capture_output=True, text=True, check=False)
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertIn("Setup Wizard", res.stdout)

            prefix = home / ".local"
            self.assertTrue((prefix / "bin" / "trogdor-desktop").is_file())
            self.assertTrue((prefix / "bin" / "trogdor").is_file())
            self.assertTrue((prefix / "share" / "trogdor" / "uninstall.sh").is_file())
            desktop_text = (prefix / "share" / "applications" / "dev.trogdor.Trogdor.desktop").read_text(encoding="utf-8")
            self.assertIn(f"Exec={prefix / 'bin' / 'trogdor-desktop'}\n", desktop_text)
            for size in ICON_SIZES:
                self.assertTrue((prefix / "share" / "icons" / "hicolor" / f"{size}x{size}" / "apps" / "dev.trogdor.Trogdor.png").is_file())

            rc_text = bashrc.read_text(encoding="utf-8")
            self.assertIn("export EXISTING_VAR=1\n# >>> trogdor bin >>>\n", rc_text)
            self.assertEqual(rc_text.count("# >>> trogdor bin >>>"), 1)
            self.assertEqual(rc_text.count("# <<< trogdor bin <<<"), 1)

            # Re-install must remain idempotent (no duplicate PATH blocks).
            res2 = subprocess.run(install_cmd, env=env, capture_output=True, text=True, check=False)
            self.assertEqual(res2.returncode, 0, res2.stderr)
            self.assertEqual(bashrc.read_text(encoding="utf-8").count("# >>> trogdor bin >>>"), 1)

            # Replace installed trogdor CLI with a stub recording `uninstall --yes`.
            marker_file = root / "uninstall-called.txt"
            (prefix / "bin" / "trogdor").write_text(
                f"#!/bin/sh\n"
                f"if [ \"$1\" = \"uninstall\" ] && [ \"$2\" = \"--help\" ]; then exit 0; fi\n"
                f"printf '%s\\n' \"$*\" > '{marker_file}'\n",
                encoding="utf-8",
            )
            os.chmod(prefix / "bin" / "trogdor", 0o755)

            uninstall_res = subprocess.run(
                [str(extracted / "uninstall.sh")],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(uninstall_res.returncode, 0, uninstall_res.stderr)
            self.assertTrue(marker_file.is_file())
            self.assertEqual(marker_file.read_text(encoding="utf-8").strip(), "uninstall --yes")
            self.assertFalse((prefix / "bin" / "trogdor-desktop").exists())
            self.assertFalse((prefix / "bin" / "trogdor").exists())
            self.assertFalse((prefix / "share" / "applications" / "dev.trogdor.Trogdor.desktop").exists())
            for size in ICON_SIZES:
                self.assertFalse((prefix / "share" / "icons" / "hicolor" / f"{size}x{size}" / "apps" / "dev.trogdor.Trogdor.png").exists())
            self.assertEqual(bashrc.read_text(encoding="utf-8").strip(), "export EXISTING_VAR=1")
            # User data preserved without --purge-data.
            self.assertTrue((user_data / "state.sqlite3").is_file())

            # Explicit --purge-data removes user data.
            purge_res = subprocess.run(
                [str(extracted / "uninstall.sh"), "--purge-data"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(purge_res.returncode, 0, purge_res.stderr)
            self.assertFalse(user_data.exists())

            # --no-path must not touch RC files.
            no_path_res = subprocess.run(
                [str(extracted / "install.sh"), "--no-path"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(no_path_res.returncode, 0, no_path_res.stderr)
            self.assertNotIn("# >>> trogdor bin >>>", bashrc.read_text(encoding="utf-8"))

            # Malformed RC blocks (unclosed begin, nested begin, stray end, duplicate blocks) must be left untouched.
            malformed_cases = (
                "export KEEP=1\n# >>> trogdor bin >>>\nexport IMPORTANT=2\n",
                "export KEEP=1\n# >>> trogdor bin >>>\n# >>> trogdor bin >>>\nexport X=1\n# <<< trogdor bin <<<\n",
                "export KEEP=1\n# <<< trogdor bin <<<\n",
                "export KEEP=1\n# >>> trogdor bin >>>\n# <<< trogdor bin <<<\n# >>> trogdor bin >>>\n# <<< trogdor bin <<<\n",
            )
            for malformed in malformed_cases:
                bashrc.write_text(malformed, encoding="utf-8")
                bad_rc_install = subprocess.run(
                    [str(extracted / "install.sh")],
                    env=env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(bad_rc_install.returncode, 0, bad_rc_install.stderr)
                self.assertEqual(bashrc.read_text(encoding="utf-8"), malformed)
                bad_rc_uninstall = subprocess.run(
                    [str(extracted / "uninstall.sh")],
                    env=env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(bad_rc_uninstall.returncode, 0, bad_rc_uninstall.stderr)
                self.assertEqual(bashrc.read_text(encoding="utf-8"), malformed)

            # Read-only RC file must be skipped cleanly without leaving orphaned temp files.
            bashrc.write_text("export RO=1\n", encoding="utf-8")
            os.chmod(bashrc, 0o444)
            try:
                ro_res = subprocess.run(
                    [str(extracted / "install.sh")],
                    env=env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(ro_res.returncode, 0, ro_res.stderr)
                self.assertEqual(bashrc.read_text(encoding="utf-8"), "export RO=1\n")
                self.assertEqual([p.name for p in home.glob(".trogdor-rc.*")], [])
            finally:
                os.chmod(bashrc, 0o644)

            # HOME containing traversal (..) must be rejected even when --prefix is passed.
            bad_home_env = dict(env, HOME=str(home) + "/../escape")
            for script_name in ("install.sh", "uninstall.sh"):
                bad_home_res = subprocess.run(
                    [str(extracted / script_name), "--prefix", str(prefix), "--no-path"],
                    env=bad_home_env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertNotEqual(bad_home_res.returncode, 0)
                self.assertIn("HOME", bad_home_res.stderr)

            # Untrusted trogdor binary on ambient PATH (both symlink and regular executable!) must
            # NEVER be invoked by uninstall.sh; only ${BIN_DIR}/trogdor or ${BIN_DIR}/trogdor-desktop inside --prefix.
            self.assertNotIn("command -v trogdor", LINUX_UNINSTALL_SCRIPT.read_text(encoding="utf-8"))
            evil_dir = root / "evil-bin"
            evil_dir.mkdir()
            real_evil = root / "real-evil"
            evil_marker = root / "evil-ran.txt"
            real_evil.write_text(
                f"#!/bin/sh\necho pwned > '{evil_marker}'\n",
                encoding="utf-8",
            )
            os.chmod(real_evil, 0o755)
            # Test 1: regular executable named trogdor directly on ambient PATH, while prefix has only trogdor-desktop.
            shutil.copy2(real_evil, evil_dir / "trogdor")
            os.chmod(evil_dir / "trogdor", 0o755)
            if (prefix / "bin" / "trogdor").exists():
                (prefix / "bin" / "trogdor").unlink()
            desktop_uninstall_marker = root / "desktop-fallback-uninstall.txt"
            (prefix / "bin" / "trogdor-desktop").write_text(
                f"#!/bin/sh\n"
                f"if [ \"$1\" = \"uninstall\" ] && [ \"$2\" = \"--help\" ]; then exit 0; fi\n"
                f"printf '%s\\n' \"$*\" > '{desktop_uninstall_marker}'\n",
                encoding="utf-8",
            )
            os.chmod(prefix / "bin" / "trogdor-desktop", 0o755)
            sym_cli_env = dict(env, PATH=f"{evil_dir}:/usr/bin:/bin")
            sym_cli_res = subprocess.run(
                [str(extracted / "uninstall.sh"), "--no-path"],
                env=sym_cli_env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(sym_cli_res.returncode, 0, sym_cli_res.stderr)
            self.assertFalse(evil_marker.exists())
            self.assertEqual(
                desktop_uninstall_marker.read_text(encoding="utf-8").strip(),
                "uninstall --yes",
            )

            # Test 2: neither prefix/bin/trogdor nor prefix/bin/trogdor-desktop exists; ambient PATH trogdor STILL untouched.
            no_bin_res = subprocess.run(
                [str(extracted / "uninstall.sh"), "--no-path"],
                env=sym_cli_env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(no_bin_res.returncode, 0, no_bin_res.stderr)
            self.assertFalse(evil_marker.exists())

            # Test 3: ostree /home -> /var/home symlink validation in install-linux.sh, uninstall-linux.sh, and release_common.py.
            ostree_root = root / "ostree-sim"
            (ostree_root / "var" / "home").mkdir(parents=True)
            os.symlink("var/home", ostree_root / "home")
            my_uid = str(os.lstat(ostree_root / "home").st_uid)
            rel_common = _load(REPO_ROOT / "scripts" / "release_common.py", "release_common_ostree")
            self.assertTrue(rel_common.is_trusted_ostree_home_symlink(ostree_root / "home", int(my_uid)))
            self.assertFalse(rel_common.is_trusted_ostree_home_symlink(ostree_root / "home", int(my_uid) + 1))

            for sh_script in (LINUX_INSTALL_SCRIPT, LINUX_UNINSTALL_SCRIPT):
                # Extract functions before argument parsing and exercise is_trusted_ostree_home_link directly.
                fn_body = sh_script.read_text(encoding="utf-8").split("\nPREFIX=\"\"", 1)[0]
                probe = (
                    fn_body
                    + f'\nis_trusted_ostree_home_link "{ostree_root / "home"}" "{my_uid}"\n'
                    + f'if is_trusted_ostree_home_link "{ostree_root / "home"}" "999999"; then exit 1; fi\n'
                )
                ok_probe = subprocess.run(["sh", "-c", probe], capture_output=True, text=True, check=False)
                self.assertEqual(ok_probe.returncode, 0, f"{sh_script}: {ok_probe.stderr}")

            # Pointing to anything other than /var/home or var/home must fail closed.
            bad_link = ostree_root / "bad-home"
            (ostree_root / "other").mkdir()
            os.symlink(str(ostree_root / "other"), bad_link)
            self.assertFalse(rel_common.is_trusted_ostree_home_symlink(bad_link, int(my_uid)))
            for sh_script in (LINUX_INSTALL_SCRIPT, LINUX_UNINSTALL_SCRIPT):
                fn_body = sh_script.read_text(encoding="utf-8").split("\nPREFIX=\"\"", 1)[0]
                bad_probe = fn_body + f'\nif is_trusted_ostree_home_link "{bad_link}" "{my_uid}"; then exit 1; fi\n'
                bad_res = subprocess.run(["sh", "-c", bad_probe], capture_output=True, text=True, check=False)
                self.assertEqual(bad_res.returncode, 0, f"{sh_script}: {bad_res.stderr}")

            # bundle-linux.py rejects control chars in --exec-path and quotes spaces per Freedesktop spec.
            bad_exec = _run(
                LINUX_SCRIPT,
                [
                    "--binary",
                    str(desktop),
                    "--prefix",
                    str(root / "bad-exec-prefix"),
                    "--exec-path",
                    "trogdor-desktop\nExec=evil",
                ],
            )
            self.assertNotEqual(bad_exec.returncode, 0)
            self.assertIn("control characters", bad_exec.stderr)

            spaced_prefix = root / "prefix with spaces"
            spaced_res = _run(
                LINUX_SCRIPT,
                ["--binary", str(desktop), "--prefix", str(spaced_prefix)],
            )
            self.assertEqual(spaced_res.returncode, 0, spaced_res.stderr)
            spaced_entry = (spaced_prefix / "share" / "applications" / "dev.trogdor.Trogdor.desktop").read_text(encoding="utf-8")
            spaced_bin = (spaced_prefix / "bin" / "trogdor-desktop").resolve()
            self.assertIn(f'Exec="{spaced_bin}"\n', spaced_entry)

            # Symlinked prefix must be rejected.
            sym_prefix = root / "sym-prefix"
            os.symlink(prefix, sym_prefix)
            sym_res = subprocess.run(
                [str(extracted / "install.sh"), "--prefix", str(sym_prefix), "--no-path"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(sym_res.returncode, 0)
            self.assertIn("symbolic link", sym_res.stderr)


class WindowsReleaseTests(unittest.TestCase):
    def test_zip_layout_cli_ico_and_checksums(self) -> None:
        version = _version()
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            desktop = root / "trogdor-desktop"
            cli = root / "trogdor"
            _fake_binary(desktop, "desktop-bytes")
            _fake_binary(cli, "cli-bytes")
            output = root / "stage"
            archive = root / f"trogdor-{version}-windows-x86_64.zip"
            sums = root / "SHA256SUMS"
            proc = _run(
                WINDOWS_SCRIPT,
                [
                    "--binary",
                    str(desktop),
                    "--cli",
                    str(cli),
                    "--output",
                    str(output),
                    "--archive",
                    str(archive),
                    "--checksums",
                    str(sums),
                ],
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual((output / "trogdor-desktop.exe").read_bytes(), desktop.read_bytes())
            self.assertEqual((output / "trogdor.exe").read_bytes(), cli.read_bytes())
            _assert_ico(self, (output / "Trogdor.ico").read_bytes())
            _assert_sums(self, sums, [archive])
            with zipfile.ZipFile(archive) as archive_file:
                self.assertEqual(
                    sorted(archive_file.namelist()),
                    ["Trogdor.ico", "install.ps1", "trogdor-desktop.exe", "trogdor.exe", "uninstall.ps1"],
                )
                for info in archive_file.infolist():
                    self.assertNotIn("..", info.filename)
                    self.assertFalse(info.filename.startswith("/") or "\\" in info.filename)
                exe_mode = (archive_file.getinfo("trogdor-desktop.exe").external_attr >> 16) & 0o777
                ico_mode = (archive_file.getinfo("Trogdor.ico").external_attr >> 16) & 0o777
                ps1_mode = (archive_file.getinfo("install.ps1").external_attr >> 16) & 0o777
                self.assertEqual(exe_mode, 0o755)
                self.assertEqual(ico_mode, 0o644)
                self.assertEqual(ps1_mode, 0o644)
                _assert_ico(self, archive_file.read("Trogdor.ico"))
                self.assertEqual(archive_file.read("trogdor.exe"), cli.read_bytes())
                self.assertEqual(archive_file.read("install.ps1"), WINDOWS_INSTALL_SCRIPT.read_bytes())
                self.assertEqual(archive_file.read("uninstall.ps1"), WINDOWS_UNINSTALL_SCRIPT.read_bytes())

    def test_without_cli_omits_trogdor_exe(self) -> None:
        version = _version()
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            desktop = root / "trogdor-desktop"
            _fake_binary(desktop, "desktop")
            output = root / "stage"
            archive = root / f"trogdor-{version}-windows-arm64.zip"
            proc = _run(
                WINDOWS_SCRIPT,
                ["--binary", str(desktop), "--output", str(output), "--archive", str(archive)],
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertFalse((output / "trogdor.exe").exists())
            with zipfile.ZipFile(archive) as archive_file:
                self.assertEqual(
                    sorted(archive_file.namelist()),
                    ["Trogdor.ico", "install.ps1", "trogdor-desktop.exe", "uninstall.ps1"],
                )

    def test_updater_targz_name_and_symlink_rejection(self) -> None:
        version = _version()
        module = _load(WINDOWS_SCRIPT, "bundle_windows_under_test")
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            desktop = root / "trogdor-desktop"
            cli = root / "trogdor"
            _fake_binary(desktop, "desktop")
            _fake_binary(cli, "cli")
            output = root / "stage"
            archive = root / f"trogdor-{version}-windows-x86_64.tar.gz"
            proc = _run(
                WINDOWS_SCRIPT,
                [
                    "--binary",
                    str(desktop),
                    "--cli",
                    str(cli),
                    "--output",
                    str(output),
                    "--archive",
                    str(archive),
                ],
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            with tarfile.open(archive, "r:gz") as tar:
                self.assertEqual(
                    sorted(tar.getnames()),
                    ["Trogdor.ico", "trogdor-desktop.exe", "trogdor.exe"],
                )
                for member in tar.getmembers():
                    self.assertFalse(member.issym() or member.islnk())
                    self.assertTrue(member.isfile())
                extracted = tar.extractfile("Trogdor.ico")
                self.assertIsNotNone(extracted)
                assert extracted is not None
                _assert_ico(self, extracted.read())

            linked = root / "linked-desktop"
            os.symlink(desktop, linked)
            rejected = _run(
                WINDOWS_SCRIPT,
                ["--binary", str(linked), "--output", str(root / "other")],
            )
            self.assertNotEqual(rejected.returncode, 0)
            self.assertIn("symbolic link", rejected.stderr)
            self.assertFalse((root / "other" / "trogdor-desktop.exe").exists())

            bad = _run(
                WINDOWS_SCRIPT,
                [
                    "--binary",
                    str(desktop),
                    "--output",
                    str(root / "bad-stage"),
                    "--archive",
                    str(root / "trogdor-windows.zip"),
                ],
            )
            self.assertNotEqual(bad.returncode, 0)
            self.assertIn("trogdor-", bad.stderr)
            self.assertFalse((root / "bad-stage" / "Trogdor.ico").exists())

            ico = output / "Trogdor.ico"
            ico.unlink()
            os.symlink(output / "trogdor-desktop.exe", ico)
            with self.assertRaises(RuntimeError) as raised:
                module.write_release_archive(output, archive, version, include_cli=True)
            self.assertIn("symbolic link", str(raised.exception))

    def test_windows_installer_scripts_contract(self) -> None:
        install_ps1 = WINDOWS_INSTALL_SCRIPT.read_text(encoding="utf-8")
        uninstall_ps1 = WINDOWS_UNINSTALL_SCRIPT.read_text(encoding="utf-8")
        for script_text in (install_ps1, uninstall_ps1):
            self.assertIn("$ErrorActionPreference = 'Stop'", script_text)
            self.assertIn("Set-StrictMode -Version Latest", script_text)
            self.assertIn("ReparsePoint", script_text)
            self.assertIn("FindFirstFileW", script_text)
            self.assertIn("IO_REPARSE_TAG_SYMLINK", script_text)
            self.assertIn("0xA000000C", script_text)
            self.assertIn("IO_REPARSE_TAG_MOUNT_POINT", script_text)
            self.assertIn("0xA0000003", script_text)
            self.assertIn("IsDangerousLinkTag", script_text)
            self.assertNotIn("Invoke-Expression", script_text)
            self.assertIsNone(re.search(r"\biex\b", script_text, re.IGNORECASE))
            self.assertNotIn("[Environment]::SetEnvironmentVariable('Path'", script_text)
            self.assertNotIn("[Environment]::GetEnvironmentVariable('Path'", script_text)
            self.assertIn("[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)", script_text)
            self.assertIn("[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames", script_text)
            self.assertIn("[Microsoft.Win32.RegistryValueKind]::ExpandString", script_text)
            self.assertIn(r"HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Trogdor", script_text)
            self.assertIn("Trogdor.lnk", script_text)

        for key in (
            "'DisplayName'",
            "'DisplayVersion'",
            "'DisplayIcon'",
            "'InstallLocation'",
            "'UninstallString'",
            "'NoModify'",
            "'NoRepair'",
        ):
            self.assertIn(key, install_ps1)
        self.assertIn(
            "-File \"' + $uninstallDest + '\" -InstallDir \"' + $InstallDir + '\"'",
            install_ps1,
        )
        self.assertIn("[char]59, [char]44", install_ps1)
        self.assertIn("$segment -eq '..'", install_ps1)
        self.assertIn(
            "[System.IO.Path]::GetFullPath($Source) -ieq [System.IO.Path]::GetFullPath($Destination)",
            install_ps1,
        )

        self.assertIn("uninstall --yes", uninstall_ps1)
        self.assertIn("[switch]$PurgeData", uninstall_ps1)
        self.assertIn("if ($PurgeData)", uninstall_ps1)
        self.assertIn("[char]59, [char]44", uninstall_ps1)
        self.assertIn("$segment -eq '..'", uninstall_ps1)
        self.assertIn("InstallLocation", uninstall_ps1)
        self.assertIn("function Remove-TreeNoFollow", uninstall_ps1)
        self.assertIn("[int]$MaxDepth = 32", uninstall_ps1)
        self.assertIn("[System.IO.Directory]::Delete($entry, $false)", uninstall_ps1)
        self.assertIn("[System.IO.File]::Delete($entry)", uninstall_ps1)
        self.assertNotIn("Remove-Item -LiteralPath $safe -Recurse -Force", uninstall_ps1)
        # Ensure installed binaries are removed BEFORE deleting HKCU Uninstall metadata.
        bin_remove_idx = uninstall_ps1.index("foreach ($fileName in @('trogdor-desktop.exe'")
        reg_remove_idx = uninstall_ps1.index("Remove-Item -LiteralPath $regPath -Recurse -Force")
        self.assertLess(bin_remove_idx, reg_remove_idx)
        self.assertIn("Write-Warning \"Could not remove empty directory", uninstall_ps1)


class ReleaseWorkflowTests(unittest.TestCase):
    def test_publish_names_match_updater_and_checksums(self) -> None:
        module = _load(REPO_ROOT / "scripts" / "release_common.py", "release_common_publish")
        version = module.cargo_version(REPO_ROOT)
        names = module.workflow_publish_names(version)
        self.assertEqual(
            names,
            (
                f"trogdor-{version}-macos-arm64.tar.gz",
                f"Trogdor-{version}-macos-arm64.dmg",
                f"trogdor-{version}-macos-x86_64.tar.gz",
                f"Trogdor-{version}-macos-x86_64.dmg",
                f"trogdor-{version}-linux-x86_64.tar.gz",
                f"trogdor-{version}-windows-x86_64.zip",
                f"trogdor-{version}-windows-x86_64.tar.gz",
            ),
        )
        for os_name, arch in (
            ("macos", "arm64"),
            ("macos", "x86_64"),
            ("linux", "x86_64"),
            ("windows", "x86_64"),
        ):
            self.assertIn(f"trogdor-{version}-{os_name}-{arch}.tar.gz", names)
        with self.assertRaises(RuntimeError):
            module.workflow_publish_names("0.1.0 bad")

        with tempfile.TemporaryDirectory() as tmp:
            dist = pathlib.Path(tmp)
            artifacts = []
            for name in names:
                path = dist / name
                path.write_bytes(name.encode("ascii"))
                artifacts.append(path)
            sums = module.write_publish_checksums(dist, REPO_ROOT)
            _assert_sums(self, sums, artifacts)
            (dist / "extra.bin").write_bytes(b"nope")
            with self.assertRaises(RuntimeError) as raised:
                module.write_publish_checksums(dist, REPO_ROOT)
            self.assertIn("Unexpected", str(raised.exception))
            (dist / "extra.bin").unlink()
            for name in module._intel_macos_names(version):
                (dist / name).unlink()
            sums = module.write_publish_checksums(dist, REPO_ROOT)
            listed = [line[66:] for line in sums.read_text(encoding="ascii").splitlines()]
            self.assertEqual(listed, [name for name in names if "macos-x86_64" not in name])
            (dist / f"trogdor-{version}-macos-x86_64.tar.gz").write_bytes(b"only-one")
            with self.assertRaises(RuntimeError) as raised:
                module.write_publish_checksums(dist, REPO_ROOT)
            self.assertIn("together", str(raised.exception))

    def test_rc_and_stable_release_plan_and_rejections(self) -> None:
        module = _load(REPO_ROOT / "scripts" / "release_common.py", "release_plan_test")
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            def version(v):
                (root / "Cargo.toml").write_text(f'[package]\nname = "trogdor"\nversion = "{v}"\n')
                (root / "Cargo.lock").write_text(f'[[package]]\nname = "trogdor"\nversion = "{v}"\n')
            def git(*args):
                return subprocess.run(["git", *args], cwd=root, capture_output=True, text=True, check=True)
            git("init", "-b", "main")
            version("0.2.0")
            git("add", "Cargo.toml", "Cargo.lock")
            git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false", "commit", "-m", "fixture")
            git("update-ref", "refs/remotes/origin/main", "HEAD")
            self.assertEqual(module.release_plan(root, "tag", "v0.2.0", False)["prerelease"], "false")
            git("checkout", "-b", "candidate")
            version("0.3.0")
            git("add", "Cargo.toml", "Cargo.lock")
            git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false", "commit", "-m", "off-main")
            with self.assertRaisesRegex(RuntimeError, "origin/main"):
                module.release_plan(root, "tag", "v0.3.0", False)
            for v in ("0.2.0-rc.1", "0.2.0-rc.10"):
                version(v)
                self.assertEqual(module.release_plan(root, "tag", "v" + v, False)["prerelease"], "true")
                self.assertEqual(module.release_plan(root, "branch", "candidate", True)["dry_run"], "true")
                with self.assertRaisesRegex(RuntimeError, "matching version tag"):
                    module.release_plan(root, "branch", "candidate", False)
                with self.assertRaisesRegex(RuntimeError, "exactly match"):
                    module.release_plan(root, "tag", "v0.2.0", True)
            for v in ("0.2.0-beta.1", "0.2.0-rc.0", "0.2.0-rc.01", "0.2.0+build", "01.2.3", "0.2.0;echo bad", "0.2.0-rc.18446744073709551616"):
                version(v)
                with self.assertRaisesRegex(RuntimeError, "Release version"):
                    module.release_plan(root, "tag", "v" + v, False)
            version("0.2.0-rc.1")
            (root / "Cargo.lock").write_text('[[package]]\nname = "trogdor"\nversion = "0.2.0"\n')
            with self.assertRaisesRegex(RuntimeError, "Cargo.lock"):
                module.release_plan(root, "tag", "v0.2.0-rc.1", True)

    def test_public_releases_require_complete_signing_credentials(self) -> None:
        module = _load(REPO_ROOT / "scripts" / "release_common.py", "release_secrets_test")
        with self.assertRaisesRegex(RuntimeError, "APPLE_DEVELOPER_ID"):
            module.validate_release_secrets({})
        signing_spec, _pub = module.generate_ephemeral_signing_key("test-rel-key")
        base = {
            "APPLE_DEVELOPER_ID": "fixture-secret-not-logged",
            "APPLE_CERTIFICATE_P12": "fixture-secret-not-logged",
            "APPLE_CERTIFICATE_PASSWORD": "fixture-secret-not-logged",
            "TROGDOR_RELEASE_SIGNING_KEY": signing_spec,
        }
        for method in (("APPLE_NOTARY_KEY", "APPLE_NOTARY_KEY_ID", "APPLE_NOTARY_ISSUER"), ("APPLE_NOTARY_APPLE_ID", "APPLE_NOTARY_PASSWORD", "APPLE_NOTARY_TEAM_ID")):
            env = dict(base, **{k: "fixture-secret-not-logged" for k in method})
            module.validate_release_secrets(env)
            del env[method[0]]
            with self.assertRaises(RuntimeError) as raised:
                module.validate_release_secrets(env)
            self.assertNotIn("fixture-secret-not-logged", str(raised.exception))
            self.assertNotIn(signing_spec, str(raised.exception))
            env_missing_sig = dict(base, **{k: "fixture-secret-not-logged" for k in method})
            del env_missing_sig["TROGDOR_RELEASE_SIGNING_KEY"]
            with self.assertRaisesRegex(RuntimeError, "TROGDOR_RELEASE_SIGNING_KEY"):
                module.validate_release_secrets(env_missing_sig)
            env_bad_sig = dict(
                base,
                TROGDOR_RELEASE_SIGNING_KEY="bad-secret-value-not-logged",
                **{k: "fixture-secret-not-logged" for k in method},
            )
            with self.assertRaises(RuntimeError) as bad_raised:
                module.validate_release_secrets(env_bad_sig)
            self.assertNotIn("bad-secret-value-not-logged", str(bad_raised.exception))

    def test_tomllib_cargo_version_homebrew_sync_atomic_staging_and_ed25519_sig(self) -> None:
        module = _load(REPO_ROOT / "scripts" / "release_common.py", "release_common_phase2")
        # 1. Live repo Homebrew Cask syncs with Cargo.toml.
        self.assertEqual(module.verify_homebrew_version_sync(REPO_ROOT), module.cargo_version(REPO_ROOT))

        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            # Missing Cargo.toml raises RuntimeError (never falls back to "0.1.0").
            with self.assertRaises(RuntimeError):
                module.cargo_version(root)

            # Section-aware tomllib parsing ignores [dependencies] or [workspace] version keys.
            (root / "Cargo.toml").write_text(
                '[workspace.package]\nversion = "9.9.9"\n\n[package]\nname = "trogdor"\nversion = "0.4.2"\n',
                encoding="utf-8",
            )
            self.assertEqual(module.cargo_version(root), "0.4.2")

            # Symlinked Cargo.toml rejected.
            real_toml = root / "real-Cargo.toml"
            real_toml.write_text('[package]\nname = "trogdor"\nversion = "0.4.2"\n', encoding="utf-8")
            (root / "Cargo.toml").unlink()
            os.symlink(real_toml, root / "Cargo.toml")
            with self.assertRaises(RuntimeError):
                module.cargo_version(root)
            (root / "Cargo.toml").unlink()

            # Missing [package].version rejected.
            (root / "Cargo.toml").write_text('[package]\nname = "trogdor"\n', encoding="utf-8")
            with self.assertRaises(RuntimeError):
                module.cargo_version(root)

            # Homebrew Cask drift rejected.
            (root / "Cargo.toml").write_text('[package]\nname = "trogdor"\nversion = "0.1.11"\n', encoding="utf-8")
            cask_dir = root / "packaging" / "homebrew"
            cask_dir.mkdir(parents=True)
            (cask_dir / "trogdor.rb").write_text('cask "trogdor" do\n  version "0.1.0"\nend\n', encoding="utf-8")
            with self.assertRaisesRegex(RuntimeError, "out of sync"):
                module.verify_homebrew_version_sync(root)
            (cask_dir / "trogdor.rb").write_text('cask "trogdor" do\n  version "0.1.11"\nend\n', encoding="utf-8")
            self.assertEqual(module.verify_homebrew_version_sync(root), "0.1.11")

            # 2. Unpredictable O_EXCL | O_NOFOLLOW 0o600 staging.
            dest_file = root / "staged-out" / "artifact.tar.gz"
            fd, staged_tmp = module._open_atomic_staging_file(dest_file)
            os.close(fd)
            self.assertFalse(staged_tmp.name.endswith(f".{os.getpid()}"))
            self.assertEqual(stat.S_IMODE(staged_tmp.stat().st_mode), 0o600)
            staged_tmp.unlink()

            # 3. Deterministic Ed25519 SHA256SUMS.sig round-trip & tamper rejection.
            dist = root / "dist"
            dist.mkdir()
            art = dist / "trogdor-0.1.11-linux-x86_64.tar.gz"
            art.write_bytes(b"tarball-payload")
            sums_path = dist / "SHA256SUMS"
            module.write_checksums([art], sums_path)
            key_spec, pubkey = module.generate_ephemeral_signing_key("trogdor-test-kid")
            sig_path = module.sign_publish_checksums(sums_path, key_spec)
            sig_path_repeat = dist / "SHA256SUMS.sig"
            sig_bytes_1 = sig_path.read_bytes()
            module.sign_publish_checksums(sums_path, key_spec)
            self.assertEqual(sig_bytes_1, sig_path_repeat.read_bytes())
            module.verify_publish_checksums_signature(
                sums_path.read_bytes(),
                sig_bytes_1,
                {"trogdor-test-kid": pubkey},
            )
            with self.assertRaises(RuntimeError):
                module.verify_publish_checksums_signature(
                    b"0" * 64 + b"  trogdor-0.1.11-linux-x86_64.tar.gz\n",
                    sig_bytes_1,
                    {"trogdor-test-kid": pubkey},
                )
            with self.assertRaises(RuntimeError):
                module.verify_publish_checksums_signature(
                    sums_path.read_bytes(),
                    sig_bytes_1,
                    {"wrong-kid": pubkey},
                )

    def test_release_workflow_and_cask_contract(self) -> None:
        workflow = (REPO_ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        self.assertIn('tags:\n      - "v*"', workflow)
        self.assertIn("dry_run:", workflow)
        self.assertIn("macos-15", workflow)
        self.assertIn("ubuntu-latest", workflow)
        self.assertIn("windows-latest", workflow)
        self.assertIn("aarch64-apple-darwin", workflow)
        self.assertIn("x86_64-apple-darwin", workflow)
        self.assertIn("x86_64-unknown-linux-gnu", workflow)
        self.assertIn("x86_64-pc-windows-msvc", workflow)
        self.assertIn("cargo fmt --check", workflow)
        self.assertIn(
            "cargo clippy --locked --all-targets --features desktop -- -D warnings",
            workflow,
        )
        self.assertIn("cargo test --locked --all-targets --features desktop", workflow)
        self.assertIn("contents: read", workflow)
        self.assertEqual(workflow.count("contents: write"), 1)
        self.assertIn("draft: true", workflow)
        self.assertIn('prerelease: ${{ needs.prepare.outputs.prerelease == \'true\' }}', workflow)
        self.assertIn('gh release edit "$RELEASE_TAG" --draft=false --prerelease --latest=false', workflow)
        self.assertIn("needs: [prepare, package]", workflow)
        self.assertIn("release_plan", workflow)
        self.assertIn("validate_release_secrets", workflow)
        self.assertIn("body_path: CHANGELOG.md", workflow)
        self.assertIn("write_publish_checksums", workflow)
        self.assertIn("sign_publish_checksums", workflow)
        self.assertIn("sha256sum -c SHA256SUMS", workflow)
        self.assertIn("--sign -", workflow)
        self.assertIn("continue-on-error: true", workflow)
        self.assertIn("trogdor-dist-intel", workflow)
        self.assertIn("Cleanup macOS signing keychain and notary key", workflow)
        self.assertIn("if: always() && matrix.kind == 'macos'", workflow)
        self.assertIn("APPLE_DEVELOPER_ID", workflow)
        self.assertIn("APPLE_NOTARY_KEY", workflow)
        self.assertIn("TROGDOR_RELEASE_SIGNING_KEY", workflow)
        # Every GitHub Action in release.yml and ci.yml must be pinned to an immutable 40-char commit SHA.
        ci_workflow = (REPO_ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        for wf_name, wf_text in (("release.yml", workflow), ("ci.yml", ci_workflow)):
            uses_refs = re.findall(r"^\s*-?\s*uses:\s*([^\s#]+)", wf_text, re.MULTILINE)
            self.assertGreater(len(uses_refs), 0, wf_name)
            for ref in uses_refs:
                self.assertRegex(ref, r"^[^@]+@[0-9a-f]{40}$", f"Unpinned action in {wf_name}: {ref}")
        # Intel cargo build must execute BEFORE signing keychain creation or AuthKey_trogdor.p8 write.
        intel_build_pos = workflow.index('cargo build --locked --release --features desktop --bins --target "$INTEL_TARGET"')
        keychain_create_pos = workflow.index('security create-keychain -p "$keychain_password" "$keychain"')
        notary_write_pos = workflow.index('printf \'%s\\n\' "$APPLE_NOTARY_KEY" > "$key_path"')
        self.assertLess(intel_build_pos, keychain_create_pos)
        self.assertLess(intel_build_pos, notary_write_pos)
        self.assertIn(
            "softprops/action-gh-release@8a0cd651e5b2365bd640854a3fa5dfc70e4875f3",
            workflow,
        )
        publish = workflow.split("publish:", 1)[1]
        self.assertIn("contents: write", publish)
        self.assertNotIn("contents: write", workflow.split("publish:", 1)[0])

        cask = (REPO_ROOT / "packaging/homebrew/trogdor.rb").read_text(encoding="utf-8")
        # The Cask is a stable template, independent of an RC build version.
        self.assertRegex(cask, r'version "[0-9]+\.[0-9]+\.[0-9]+"')
        self.assertIn('cask "trogdor" do', cask)
        self.assertIn("Trogdor-#{version}-macos-arm64.dmg", cask)
        self.assertIn('binary "#{appdir}/Trogdor.app/Contents/MacOS/trogdor"', cask)
        self.assertIn("PLACEHOLDER_SHA256_FROM_SHA256SUMS", cask)
        self.assertIn("brew tap", cask)


if __name__ == "__main__":
    unittest.main()
