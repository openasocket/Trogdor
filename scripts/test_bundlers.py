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
                desktop_member = tar.getmember("bin/trogdor-desktop")
                cli_member = tar.getmember("bin/trogdor")
                self.assertTrue(desktop_member.mode & stat.S_IXUSR)
                self.assertTrue(cli_member.mode & stat.S_IXUSR)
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
                    ["Trogdor.ico", "trogdor-desktop.exe", "trogdor.exe"],
                )
                for info in archive_file.infolist():
                    self.assertNotIn("..", info.filename)
                    self.assertFalse(info.filename.startswith("/") or "\\" in info.filename)
                exe_mode = (archive_file.getinfo("trogdor-desktop.exe").external_attr >> 16) & 0o777
                ico_mode = (archive_file.getinfo("Trogdor.ico").external_attr >> 16) & 0o777
                self.assertEqual(exe_mode, 0o755)
                self.assertEqual(ico_mode, 0o644)
                _assert_ico(self, archive_file.read("Trogdor.ico"))
                self.assertEqual(archive_file.read("trogdor.exe"), cli.read_bytes())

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
                self.assertEqual(sorted(archive_file.namelist()), ["Trogdor.ico", "trogdor-desktop.exe"])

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
        base = {k: "fixture-secret-not-logged" for k in ("APPLE_DEVELOPER_ID", "APPLE_CERTIFICATE_P12", "APPLE_CERTIFICATE_PASSWORD")}
        for method in (("APPLE_NOTARY_KEY", "APPLE_NOTARY_KEY_ID", "APPLE_NOTARY_ISSUER"), ("APPLE_NOTARY_APPLE_ID", "APPLE_NOTARY_PASSWORD", "APPLE_NOTARY_TEAM_ID")):
            env = dict(base, **{k: "fixture-secret-not-logged" for k in method})
            module.validate_release_secrets(env)
            del env[method[0]]
            with self.assertRaises(RuntimeError) as raised:
                module.validate_release_secrets(env)
            self.assertNotIn("fixture-secret-not-logged", str(raised.exception))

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
        self.assertIn("sha256sum -c SHA256SUMS", workflow)
        self.assertIn("--sign -", workflow)
        self.assertIn("continue-on-error: true", workflow)
        self.assertIn("APPLE_DEVELOPER_ID", workflow)
        self.assertIn("APPLE_NOTARY_KEY", workflow)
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
