"""Unit tests for scripts/bundle-macos.py dual-binary packaging, safety rails, and WAL-safe migration."""

from __future__ import annotations

import importlib.util
import os
import pathlib
import plistlib
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import unittest


REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
SCRIPT = REPO_ROOT / "scripts" / "bundle-macos.py"
ENTITLEMENTS = REPO_ROOT / "scripts" / "entitlements-macos.plist"
FORBIDDEN_ENTITLEMENTS = {
    "com.apple.security.cs.disable-library-validation",
    "com.apple.security.cs.allow-unsigned-executable-memory",
    "com.apple.security.cs.allow-jit",
    "com.apple.security.app-sandbox",
    "keychain-access-groups",
}


def _load_bundler():
    spec = importlib.util.spec_from_file_location("bundle_macos_under_test", SCRIPT)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Could not load {SCRIPT}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class _Env:
    def __init__(self, updates: dict[str, str | None]) -> None:
        self.updates = updates
        self.previous: dict[str, str | None] = {}

    def __enter__(self) -> None:
        for key, value in self.updates.items():
            self.previous[key] = os.environ.get(key)
            if value is None:
                os.environ.pop(key, None)
            else:
                os.environ[key] = value

    def __exit__(self, *_) -> None:
        for key, value in self.previous.items():
            if value is None:
                os.environ.pop(key, None)
            else:
                os.environ[key] = value


def _make_fake_binary(path: pathlib.Path, label: str) -> None:
    path.write_text(f"#!/bin/sh\necho {label}\n", encoding="utf-8")
    os.chmod(path, 0o755)


def _create_wal_db(db_path: pathlib.Path, demo_value: str | None, account_id: str) -> None:
    db_path.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(str(db_path))
    conn.execute("PRAGMA journal_mode=WAL;")
    conn.execute("CREATE TABLE metadata(name TEXT PRIMARY KEY, value TEXT NOT NULL);")
    conn.execute("CREATE TABLE accounts(id TEXT PRIMARY KEY);")
    if demo_value is not None:
        conn.execute("INSERT INTO metadata(name, value) VALUES('demo', ?);", (demo_value,))
    conn.execute("INSERT INTO accounts(id) VALUES(?);", (account_id,))
    conn.commit()
    # Keep a second transaction pending in WAL (no checkpoint) to verify sqlite3.backup captures WAL frames.
    conn.execute("INSERT INTO accounts(id) VALUES(?);", (f"{account_id}-wal",))
    conn.commit()
    conn.close()


class BundleMacosTests(unittest.TestCase):
    def test_refuses_render_with_install(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            bin_desktop = root / "trogdor-desktop"
            _make_fake_binary(bin_desktop, "desktop")
            proc = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(bin_desktop),
                    "--output",
                    str(root / "Render.app"),
                    "--render",
                    "--install",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("--render cannot be combined with --install", proc.stderr)

    def test_dual_binary_install_and_wal_migration(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            home = root / "home"
            home.mkdir()
            legacy = root / "legacy-desktop"
            _create_wal_db(legacy / "state.sqlite3", demo_value=None, account_id="acct-real")
            (legacy / "profiles" / "acct-real").mkdir(parents=True)
            (legacy / "profiles" / "acct-real" / "marker.txt").write_text("ok", encoding="utf-8")

            bin_desktop = root / "trogdor-desktop"
            bin_cli = root / "trogdor"
            _make_fake_binary(bin_desktop, "desktop")
            _make_fake_binary(bin_cli, "cli")

            out_app = root / "out" / "Trogdor.app"
            proc = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(bin_desktop),
                    "--cli",
                    str(bin_cli),
                    "--output",
                    str(out_app),
                    "--install",
                    "--home",
                    str(home),
                    "--legacy-data-dir",
                    str(legacy),
                ],
                capture_output=True,
                text=True,
                check=True,
            )
            self.assertIn("Data migration: migrated", proc.stdout)

            installed_app = home / "Applications" / "Trogdor.app"
            self.assertTrue((installed_app / "Contents" / "MacOS" / "trogdor-desktop").is_file())
            self.assertTrue((installed_app / "Contents" / "MacOS" / "trogdor").is_file())
            plist = plistlib.loads((installed_app / "Contents" / "Info.plist").read_bytes())
            self.assertEqual(plist["CFBundleIdentifier"], "dev.trogdor.desktop")
            self.assertFalse(plist["LSUIElement"])

            cli_link = home / ".local" / "bin" / "trogdor"
            self.assertTrue(cli_link.is_symlink())
            self.assertEqual(
                cli_link.resolve(),
                (installed_app / "Contents" / "MacOS" / "trogdor").resolve(),
            )

            migrated_db = home / "Library" / "Application Support" / "dev.Trogdor.Trogdor" / "state.sqlite3"
            self.assertTrue(migrated_db.is_file())
            conn = sqlite3.connect(str(migrated_db))
            ids = {row[0] for row in conn.execute("SELECT id FROM accounts").fetchall()}
            conn.close()
            self.assertEqual(ids, {"acct-real", "acct-real-wal"})
            self.assertTrue(
                (
                    home
                    / "Library"
                    / "Application Support"
                    / "dev.Trogdor.Trogdor"
                    / "profiles"
                    / "acct-real"
                    / "marker.txt"
                ).is_file()
            )

    def test_skips_demo_db_true_and_1_and_never_overwrites_existing_dest_db(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            home = root / "home"
            home.mkdir()
            bin_desktop = root / "trogdor-desktop"
            _make_fake_binary(bin_desktop, "desktop")
            out_app = root / "out" / "Trogdor.app"
            dst_db = home / "Library" / "Application Support" / "dev.Trogdor.Trogdor" / "state.sqlite3"

            for idx, demo_marker in enumerate(("true", "1")):
                legacy_demo = root / f"legacy-demo-{idx}"
                _create_wal_db(legacy_demo / "state.sqlite3", demo_value=demo_marker, account_id="demo-1")
                proc = subprocess.run(
                    [
                        sys.executable,
                        str(SCRIPT),
                        "--binary",
                        str(bin_desktop),
                        "--output",
                        str(out_app),
                        "--install",
                        "--home",
                        str(home),
                        "--legacy-data-dir",
                        str(legacy_demo),
                    ],
                    capture_output=True,
                    text=True,
                    check=True,
                )
                self.assertIn("Data migration: skipped_demo", proc.stdout)
                self.assertFalse(dst_db.exists())

            # Create an existing real DB at destination and verify a subsequent install never overwrites it.
            _create_wal_db(dst_db, demo_value=None, account_id="already-there")
            legacy_other = root / "legacy-other"
            _create_wal_db(legacy_other / "state.sqlite3", demo_value=None, account_id="should-not-overwrite")
            proc2 = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(bin_desktop),
                    "--output",
                    str(out_app),
                    "--install",
                    "--home",
                    str(home),
                    "--legacy-data-dir",
                    str(legacy_other),
                ],
                capture_output=True,
                text=True,
                check=True,
            )
            self.assertIn("Data migration: existing_dest_kept", proc2.stdout)
            conn = sqlite3.connect(str(dst_db))
            ids = {row[0] for row in conn.execute("SELECT id FROM accounts").fetchall()}
            conn.close()
            self.assertEqual(ids, {"already-there", "already-there-wal"})

    def test_refuses_symlinked_applications_target_regular_file_and_wal_sidecar_symlink(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            bin_desktop = root / "trogdor-desktop"
            _make_fake_binary(bin_desktop, "desktop")

            # 1. Symlinked ~/Applications/Trogdor.app rejected
            home = root / "home-sym"
            (home / "Applications").mkdir(parents=True)
            decoy = root / "decoy.app"
            decoy.mkdir()
            os.symlink(str(decoy), home / "Applications" / "Trogdor.app")
            proc = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(bin_desktop),
                    "--output",
                    str(root / "out1" / "Trogdor.app"),
                    "--install",
                    "--home",
                    str(home),
                    "--legacy-data-dir",
                    str(root / "missing"),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("symbolic link", proc.stderr)

            # 2. Regular file at ~/Applications/Trogdor.app rejected
            home_file = root / "home-file"
            (home_file / "Applications").mkdir(parents=True)
            (home_file / "Applications" / "Trogdor.app").write_text("not a dir", encoding="utf-8")
            proc2 = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(bin_desktop),
                    "--output",
                    str(root / "out2" / "Trogdor.app"),
                    "--install",
                    "--home",
                    str(home_file),
                    "--legacy-data-dir",
                    str(root / "missing"),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc2.returncode, 0)
            self.assertIn("non-directory", proc2.stderr)

            # 3. Symlinked WAL sidecar in legacy dir rejected
            home_wal = root / "home-wal"
            home_wal.mkdir()
            legacy_wal = root / "legacy-wal"
            _create_wal_db(legacy_wal / "state.sqlite3", demo_value=None, account_id="acct")
            decoy_wal = root / "decoy-wal"
            decoy_wal.write_text("evil", encoding="utf-8")
            wal_path = legacy_wal / "state.sqlite3-wal"
            if wal_path.exists():
                wal_path.unlink()
            os.symlink(str(decoy_wal), wal_path)
            proc3 = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(bin_desktop),
                    "--output",
                    str(root / "out3" / "Trogdor.app"),
                    "--install",
                    "--home",
                    str(home_wal),
                    "--legacy-data-dir",
                    str(legacy_wal),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc3.returncode, 0)
            self.assertIn("symbolic link", proc3.stderr)

    def test_entitlements_plist_is_network_client_only(self) -> None:
        info = plistlib.loads(ENTITLEMENTS.read_bytes())
        self.assertEqual(info, {"com.apple.security.network.client": True})
        self.assertTrue(FORBIDDEN_ENTITLEMENTS.isdisjoint(info))

    def test_developer_id_codesign_uses_runtime_and_adhoc_does_not(self) -> None:
        module = _load_bundler()
        with tempfile.TemporaryDirectory() as td:
            bundle = pathlib.Path(td) / "Trogdor.app"
            macos = bundle / "Contents" / "MacOS"
            macos.mkdir(parents=True)
            desktop = macos / "trogdor-desktop"
            cli = macos / "trogdor"
            desktop.write_text("desktop", encoding="utf-8")
            cli.write_text("cli", encoding="utf-8")
            calls: list[list[str]] = []

            def fake_run(cmd, check=False, **_kwargs):
                calls.append(list(cmd))
                return subprocess.CompletedProcess(cmd, 0)

            original_run = module.subprocess.run
            module.subprocess.run = fake_run
            try:
                module.sign_bundle(bundle, "-")
                self.assertEqual(len(calls), 4)
                for cmd in calls[:3]:
                    self.assertEqual(cmd[:3], ["codesign", "--force", "--sign"])
                    self.assertEqual(cmd[3], "-")
                    self.assertNotIn("--options", cmd)
                    self.assertNotIn("--timestamp", cmd)
                    self.assertNotIn("--entitlements", cmd)
                self.assertEqual(calls[3][:4], ["codesign", "--verify", "--deep", "--strict"])

                calls.clear()
                identity = "Developer ID Application: Trogdor (TEAMID1234)"
                module.sign_bundle(bundle, identity)
                signed = [cmd for cmd in calls if "--sign" in cmd]
                self.assertEqual(len(signed), 3)
                for cmd in signed:
                    self.assertEqual(cmd[3], identity)
                    self.assertEqual(cmd[cmd.index("--options") + 1], "runtime")
                    self.assertIn("--timestamp", cmd)
                    entitlement = cmd[cmd.index("--entitlements") + 1]
                    self.assertTrue(entitlement.endswith("entitlements-macos.plist"))
                    self.assertTrue(pathlib.Path(entitlement).is_file())
                self.assertEqual(calls[-1][:4], ["codesign", "--verify", "--deep", "--strict"])
                self.assertNotIn("--options", calls[-1])

                link = macos / "trogdor"
                link.unlink()
                os.symlink(desktop, link)
                with self.assertRaises(RuntimeError) as raised:
                    module.sign_bundle(bundle, "-")
                self.assertIn("symbolic link", str(raised.exception))
            finally:
                module.subprocess.run = original_run

    def test_notary_auth_prefers_api_key_and_keeps_password_off_argv(self) -> None:
        module = _load_bundler()
        secret = "super-secret-password-value"
        with tempfile.TemporaryDirectory() as td:
            key = pathlib.Path(td) / "AuthKey.p8"
            key.write_text("not-a-real-key", encoding="utf-8")
            link = pathlib.Path(td) / "linked.p8"
            os.symlink(key, link)
            cleared = {name: None for name in (*module.NOTARY_API_ENV, *module.NOTARY_APPLE_ENV)}
            with _Env(cleared):
                with self.assertRaises(RuntimeError) as missing:
                    module.notary_auth_args()
                self.assertIn("APPLE_NOTARY_KEY", str(missing.exception))
                self.assertNotIn(secret, str(missing.exception))

                with _Env(
                    {
                        "APPLE_NOTARY_APPLE_ID": "dev@example.com",
                        "APPLE_NOTARY_PASSWORD": secret,
                        "APPLE_NOTARY_TEAM_ID": "TEAMID1234",
                    }
                ):
                    args = module.notary_auth_args()
                    self.assertIn("@env:APPLE_NOTARY_PASSWORD", args)
                    self.assertNotIn(secret, args)
                    self.assertNotIn(secret, " ".join(args))

                with _Env(
                    {
                        "APPLE_NOTARY_KEY": str(link),
                        "APPLE_NOTARY_KEY_ID": "KEYID",
                        "APPLE_NOTARY_ISSUER": "issuer-uuid",
                        "APPLE_NOTARY_APPLE_ID": "dev@example.com",
                        "APPLE_NOTARY_PASSWORD": secret,
                        "APPLE_NOTARY_TEAM_ID": "TEAMID1234",
                    }
                ):
                    with self.assertRaises(RuntimeError) as linked:
                        module.notary_auth_args()
                    self.assertIn("symbolic link", str(linked.exception).lower() + "APPLE_NOTARY_KEY")
                    self.assertNotIn(secret, str(linked.exception))

                with _Env(
                    {
                        "APPLE_NOTARY_KEY": str(key),
                        "APPLE_NOTARY_KEY_ID": "KEYID",
                        "APPLE_NOTARY_ISSUER": "issuer-uuid",
                        "APPLE_NOTARY_PASSWORD": secret,
                    }
                ):
                    args = module.notary_auth_args()
                    self.assertEqual(args[0], "--key")
                    self.assertEqual(args[1], str(key))
                    self.assertNotIn(secret, args)
                    self.assertNotIn("@env:APPLE_NOTARY_PASSWORD", args)

    def test_notarize_and_render_fail_before_packaging(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            binary = root / "missing-desktop"
            output = root / "Trogdor.app"
            base = [
                sys.executable,
                str(SCRIPT),
                "--binary",
                str(binary),
                "--output",
                str(output),
            ]
            env = os.environ.copy()
            for key in list(env):
                if key.startswith("APPLE_NOTARY_") or key.startswith("APPLE_"):
                    env.pop(key)
            env["APPLE_NOTARY_PASSWORD"] = "super-secret-password-value"

            missing = subprocess.run(
                [*base, "--sign", "Developer ID Application: Test (TEAMID1234)", "--notarize"],
                capture_output=True,
                text=True,
                check=False,
                env=env,
            )
            self.assertNotEqual(missing.returncode, 0)
            self.assertIn("APPLE_NOTARY_KEY", missing.stderr)
            self.assertIn("APPLE_NOTARY_APPLE_ID", missing.stderr)
            self.assertNotIn("super-secret-password-value", missing.stderr)
            self.assertNotIn("super-secret-password-value", missing.stdout)
            self.assertFalse(output.exists())

            ad_hoc = subprocess.run(
                [*base, "--sign", "-", "--notarize"],
                capture_output=True,
                text=True,
                check=False,
                env=env,
            )
            self.assertNotEqual(ad_hoc.returncode, 0)
            self.assertIn("Developer ID", ad_hoc.stderr)
            self.assertNotIn("super-secret-password-value", ad_hoc.stderr)

            render = subprocess.run(
                [*base, "--render", "--archive", str(root / "trogdor-0.1.0-macos-arm64.tar.gz")],
                capture_output=True,
                text=True,
                check=False,
                env=env,
            )
            self.assertNotEqual(render.returncode, 0)
            self.assertIn("--render cannot be combined", render.stderr)
            self.assertFalse(output.exists())

    def test_archive_checksums_and_dmg_match_updater_contract(self) -> None:
        module = _load_bundler()
        version = module.cargo_version(REPO_ROOT)
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            desktop = root / "trogdor-desktop"
            cli = root / "trogdor"
            _make_fake_binary(desktop, "desktop")
            _make_fake_binary(cli, "cli")
            app = root / "Trogdor.app"
            archive = root / f"trogdor-{version}-macos-arm64.tar.gz"
            dmg = root / f"Trogdor-{version}-macos-arm64.dmg"
            sums = root / "SHA256SUMS"
            proc = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(desktop),
                    "--cli",
                    str(cli),
                    "--output",
                    str(app),
                    "--archive",
                    str(archive),
                    "--dmg",
                    str(dmg),
                    "--checksums",
                    str(sums),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertTrue(archive.is_file())
            self.assertTrue(dmg.is_file())
            text = sums.read_text(encoding="ascii")
            lines = [line for line in text.split("\n") if line]
            self.assertEqual(
                [line[66:] for line in lines],
                [archive.name, dmg.name],
            )
            self.assertEqual(len(lines), 2)
            for line, name in zip(lines, (archive.name, dmg.name)):
                self.assertEqual(len(line[:64]), 64)
                self.assertTrue(all(c in "0123456789abcdef" for c in line[:64]))
                self.assertEqual(line[64:66], "  ")
                self.assertEqual(line[66:], name)
                self.assertNotIn("..", name)
            checked = subprocess.run(
                ["shasum", "-a", "256", "-c", "SHA256SUMS"],
                cwd=root,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(checked.returncode, 0, checked.stderr)

            with tarfile.open(archive, "r:gz") as tar:
                members = tar.getmembers()
                names = [member.name for member in members]
                self.assertIn("Trogdor.app", names)
                self.assertIn("Trogdor.app/Contents/Info.plist", names)
                self.assertIn("Trogdor.app/Contents/MacOS/trogdor-desktop", names)
                self.assertIn("Trogdor.app/Contents/MacOS/trogdor", names)
                for member in members:
                    self.assertFalse(member.issym() or member.islnk())
                    self.assertTrue(member.isdir() or member.isfile())
                    self.assertTrue(member.name == "Trogdor.app" or member.name.startswith("Trogdor.app/"))
                    self.assertNotIn("..", member.name)
                plist_member = tar.extractfile("Trogdor.app/Contents/Info.plist")
                self.assertIsNotNone(plist_member)
                assert plist_member is not None
                plist = plistlib.loads(plist_member.read())
                self.assertEqual(plist["CFBundleIdentifier"], "dev.trogdor.desktop")

            mount = root / "mnt"
            mount.mkdir()
            attached = subprocess.run(
                ["hdiutil", "attach", "-nobrowse", "-readonly", "-mountpoint", str(mount), str(dmg)],
                capture_output=True,
                text=True,
                check=False,
            )
            try:
                self.assertEqual(attached.returncode, 0, attached.stderr)
                self.assertTrue((mount / "Trogdor.app" / "Contents" / "Info.plist").is_file())
                self.assertFalse((mount / "Contents").exists())
            finally:
                subprocess.run(["hdiutil", "detach", str(mount)], capture_output=True, check=False)

            rejected = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(desktop),
                    "--output",
                    str(app),
                    "--archive",
                    str(root / "trogdor-..-macos-arm64.tar.gz"),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(rejected.returncode, 0)
            self.assertIn("trogdor-", rejected.stderr)
            self.assertFalse((root / "trogdor-..-macos-arm64.tar.gz").exists())

            planted = app / "Contents" / "MacOS" / "linked"
            os.symlink(app / "Contents" / "MacOS" / "trogdor-desktop", planted)
            with self.assertRaises(RuntimeError) as raised:
                module.write_release_archive(app, archive, version)
            self.assertIn("symbolic link", str(raised.exception))

    def test_publish_distribution_notarizes_staged_dmg_before_committing_outputs(self) -> None:
        module = _load_bundler()
        version = module.cargo_version(REPO_ROOT)
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            desktop = root / "trogdor-desktop"
            cli = root / "trogdor"
            _make_fake_binary(desktop, "desktop")
            _make_fake_binary(cli, "cli")
            app = module.build_bundle(REPO_ROOT, desktop, root / "Trogdor.app", cli, False)
            dist = root / "dist"
            dist.mkdir()
            archive = dist / f"trogdor-{version}-macos-arm64.tar.gz"
            dmg = dist / f"Trogdor-{version}-macos-arm64.dmg"

            args = module.argparse.Namespace(
                archive=archive,
                dmg=dmg,
                notarize=True,
                checksums=None,
            )

            orig_notarize_app = module.notarize_app
            orig_notarize_dmg = module.notarize_dmg
            orig_write_dmg = module.write_dmg

            def fake_write_dmg(_bundle: pathlib.Path, dest: pathlib.Path) -> None:
                dest.write_bytes(b"staged-dmg-bytes")

            observed_notary_targets: list[pathlib.Path] = []

            def failing_notarize_dmg(target: pathlib.Path) -> None:
                observed_notary_targets.append(target)
                self.assertNotEqual(target.resolve(), dmg.resolve())
                self.assertFalse(dmg.exists())
                self.assertFalse(archive.exists())
                raise RuntimeError("notarytool rejected DMG")

            module.notarize_app = lambda _bundle: None
            module.write_dmg = fake_write_dmg
            module.notarize_dmg = failing_notarize_dmg
            try:
                with self.assertRaisesRegex(RuntimeError, "notarytool rejected DMG"):
                    module._publish_distribution(args, app, version)
                self.assertEqual(len(observed_notary_targets), 1)
                self.assertFalse(dmg.exists())
                self.assertFalse(archive.exists())
                # Staging directories must be cleaned up on failure.
                self.assertEqual(list(dist.iterdir()), [])

                def passing_notarize_dmg(target: pathlib.Path) -> None:
                    self.assertTrue(target.is_file())
                    self.assertFalse(dmg.exists())
                    self.assertFalse(archive.exists())

                module.notarize_dmg = passing_notarize_dmg
                module._publish_distribution(args, app, version)
                self.assertTrue(archive.is_file())
                self.assertTrue(dmg.is_file())
            finally:
                module.notarize_app = orig_notarize_app
                module.notarize_dmg = orig_notarize_dmg
                module.write_dmg = orig_write_dmg

    def test_migrate_legacy_state_is_atomic_on_profile_failure_and_resumes_incomplete_profiles(self) -> None:
        module = _load_bundler()
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            legacy = root / "legacy"
            app_support = root / "app-support"
            _create_wal_db(legacy / "state.sqlite3", demo_value=None, account_id="acct-atomic")
            (legacy / "profiles" / "acct-atomic").mkdir(parents=True)
            (legacy / "profiles" / "acct-atomic" / "auth.json").write_text("{}", encoding="utf-8")

            # 1. If profile copying fails, dst_db must NOT be committed early (no stranded DB).
            orig_copy = module._copy_real_dir_tree

            def failing_copy(_src: pathlib.Path, _dst: pathlib.Path) -> None:
                raise RuntimeError("simulated disk full during profiles copy")

            module._copy_real_dir_tree = failing_copy
            try:
                with self.assertRaisesRegex(RuntimeError, "simulated disk full"):
                    module.migrate_legacy_state(legacy, app_support)
            finally:
                module._copy_real_dir_tree = orig_copy

            self.assertFalse((app_support / "state.sqlite3").exists())
            self.assertFalse((app_support / "profiles").exists())

            # Retry after transient failure completes both DB and profiles cleanly.
            self.assertEqual(module.migrate_legacy_state(legacy, app_support), "migrated")
            self.assertTrue((app_support / "state.sqlite3").is_file())
            self.assertTrue((app_support / "profiles" / "acct-atomic" / "auth.json").is_file())

            # 2. If a pre-fix installation already had dst_db without dst_profiles, resume copies profiles
            # without clobbering dst_db.
            app_support_resume = root / "app-support-resume"
            _create_wal_db(app_support_resume / "state.sqlite3", demo_value=None, account_id="keep-existing-db")
            self.assertEqual(module.migrate_legacy_state(legacy, app_support_resume), "migrated")
            self.assertTrue((app_support_resume / "profiles" / "acct-atomic" / "auth.json").is_file())
            conn = sqlite3.connect(str(app_support_resume / "state.sqlite3"))
            ids = {row[0] for row in conn.execute("SELECT id FROM accounts").fetchall()}
            conn.close()
            self.assertEqual(ids, {"keep-existing-db", "keep-existing-db-wal"})

            # Subsequent call sees both dst_db and dst_profiles and returns existing_dest_kept.
            self.assertEqual(module.migrate_legacy_state(legacy, app_support_resume), "existing_dest_kept")

    def test_macos_tomllib_cargo_version_rejects_missing_or_symlink(self) -> None:
        module = _load_bundler()
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            with self.assertRaises(RuntimeError):
                module.cargo_version(root)
            (root / "Cargo.toml").write_text(
                '[dependencies]\nfoo = { version = "9.9.9" }\n[package]\nname = "trogdor"\nversion = "0.3.1"\n',
                encoding="utf-8",
            )
            self.assertEqual(module.cargo_version(root), "0.3.1")
            real = root / "real.toml"
            real.write_text('[package]\nname = "trogdor"\nversion = "0.3.1"\n', encoding="utf-8")
            (root / "Cargo.toml").unlink()
            os.symlink(real, root / "Cargo.toml")
            with self.assertRaises(RuntimeError):
                module.cargo_version(root)


if __name__ == "__main__":
    unittest.main()
