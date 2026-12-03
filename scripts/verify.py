#!/usr/bin/env python3
"""Canonical pre-commit, pre-push, and pre-release verification gate for Trogdor.

Usage:
  python3 scripts/verify.py --quick   # pre-commit: fmt, clippy, cargo test (+ bundler tests if scripts/packaging/ci changed)
  python3 scripts/verify.py --full    # pre-push / release: all Rust tests, all Python bundler tests, build, and E2E desktop smoke captures
"""

from __future__ import annotations

import argparse
import os
import pathlib
import platform
import subprocess
import sys


REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent


def _cargo_env() -> dict[str, str]:
    env = os.environ.copy()
    local_dir = REPO_ROOT / ".local"
    if local_dir.is_dir():
        cargo_home = local_dir / "cargo"
        tmp_dir = local_dir / "tmp"
        cargo_home.mkdir(parents=True, exist_ok=True)
        tmp_dir.mkdir(parents=True, exist_ok=True)
        env["CARGO_HOME"] = str(cargo_home)
        env["TMPDIR"] = str(tmp_dir)
    return env


def _run(label: str, cmd: list[str], env: dict[str, str]) -> int:
    print(f"\n==> {label}", flush=True)
    proc = subprocess.run(cmd, cwd=REPO_ROOT, env=env, check=False)
    if proc.returncode != 0:
        print(f"FAILED: {label} (exit {proc.returncode})", file=sys.stderr, flush=True)
    return proc.returncode


def _staged_touches_packaging(env: dict[str, str]) -> bool:
    proc = subprocess.run(
        ["git", "diff", "--cached", "--name-only"],
        cwd=REPO_ROOT,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        return True
    prefixes = ("scripts/", "packaging/", ".github/", "tests/test_bundle_macos.py", "Cargo.toml")
    return any(line.startswith(prefixes) for line in proc.stdout.splitlines())


def main() -> int:
    parser = argparse.ArgumentParser(description="Run Trogdor regression and release verification gates.")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--quick", action="store_true", help="Pre-commit gate (fmt, clippy, cargo test)")
    mode.add_argument("--full", action="store_true", help="Full pre-push / release gate (+ bundlers + E2E desktop capture smoke)")
    parser.add_argument("--skip-e2e-capture", action="store_true", help="Skip compiled-binary GPU/capture E2E smoke test")
    args = parser.parse_args()

    full = args.full or not args.quick
    env = _cargo_env()
    is_macos = platform.system() == "Darwin"
    is_windows = platform.system() == "Windows"

    steps: list[tuple[str, list[str]]] = [
        ("Rust formatting (cargo fmt --check)", ["cargo", "fmt", "--check"]),
        (
            "Rust lints (cargo clippy -D warnings)",
            ["cargo", "clippy", "--locked", "--all-targets", "--features", "desktop", "--", "-D", "warnings"],
        ),
        (
            "Rust unit + integration + desktop functional tests",
            ["cargo", "test", "--locked", "--all-targets", "--features", "desktop", "--no-fail-fast"],
        ),
    ]

    run_bundlers = full or _staged_touches_packaging(env)
    if run_bundlers and not is_windows:
        steps.append(("Packaging & installer contract tests", [sys.executable, "scripts/test_bundlers.py"]))
    if run_bundlers and is_macos:
        steps.append(
            ("macOS .app/.dmg bundle tests", [sys.executable, "-m", "unittest", "tests/test_bundle_macos.py"])
        )

    if full:
        steps.append(
            ("Desktop + CLI binary build", ["cargo", "build", "--locked", "--features", "desktop", "--bins"])
        )
        if not args.skip_e2e_capture and (is_macos or os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY")):
            exe = "trogdor-desktop.exe" if is_windows else "trogdor-desktop"
            binary = REPO_ROOT / "target" / "debug" / exe
            steps.append(
                (
                    "End-to-end compiled desktop capture smoke (4 providers + Usage + Settings)",
                    [sys.executable, "scripts/e2e_desktop_smoke.py", "--binary", str(binary)],
                )
            )

    for label, cmd in steps:
        rc = _run(label, cmd, env)
        if rc != 0:
            return rc

    print("\nALL VERIFICATION GATES PASSED.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
