#!/usr/bin/env python3
"""End-to-end rendered desktop smoke test for Trogdor.

Creates an isolated temporary HOME with synthetic logs for all 4 providers
(Antigravity, Codex, Claude with symlinked shared projects + $HOME/.claude.json
accountUuid, and Grok with dual usage.json + updates.jsonl 3h ago so 24h
auto-selects), launches the compiled `trogdor-desktop` binary in `--capture`
mode across Usage, Accounts, and all 4 provider Account Detail views, and
asserts:
  1. Exit code 0 on every capture
  2. Layout reports `0 outside viewport`
  3. Output is a valid PNG with expected dimensions and non-blank pixel variance
"""

from __future__ import annotations

import argparse
import datetime
import json
import os
import pathlib
import sqlite3
import struct
import subprocess
import sys
import tempfile
import zlib


def _iso(dt: datetime.datetime) -> str:
    return dt.astimezone(datetime.timezone.utc).isoformat().replace("+00:00", "Z")


def _build_fixture_home(home: pathlib.Path) -> None:
    now = datetime.datetime.now(datetime.timezone.utc)
    recent = now - datetime.timedelta(minutes=5)
    three_hours_ago = now - datetime.timedelta(hours=3)
    now_ms = int(now.timestamp() * 1000)

    config = home / ".config" / "crew"
    config.mkdir(parents=True, exist_ok=True)

    # 1. Antigravity (1h live)
    ag_dir = home / ".gemini" / "antigravity-cli" / "brain" / "smoke-c1" / ".system_generated" / "logs"
    ag_dir.mkdir(parents=True, exist_ok=True)
    (ag_dir / "transcript.jsonl").write_text(
        json.dumps(
            {
                "type": "PLANNER_RESPONSE",
                "created_at": _iso(recent),
                "model": "gemini-4-neon-high",
                "input_tokens": 12000,
                "output_tokens": 2500,
                "cache_read_tokens": 4000,
            }
        )
        + "\n",
        encoding="utf-8",
    )

    # 2. Codex (1h live)
    cx_dir = home / ".codex" / "sessions" / "2026" / "12" / "03"
    cx_dir.mkdir(parents=True, exist_ok=True)
    (cx_dir / "rollout-smoke.jsonl").write_text(
        "\n".join(
            [
                json.dumps(
                    {
                        "timestamp": _iso(recent - datetime.timedelta(seconds=20)),
                        "type": "turn_context",
                        "payload": {"model": "gpt-6-astra"},
                    }
                ),
                json.dumps(
                    {
                        "timestamp": _iso(recent),
                        "type": "event_msg",
                        "payload": {
                            "type": "token_count",
                            "info": {
                                "total_token_usage": {
                                    "input_tokens": 25000,
                                    "output_tokens": 4000,
                                    "cached_input_tokens": 8000,
                                    "reasoning_output_tokens": 1000,
                                }
                            },
                        },
                    }
                ),
            ]
        )
        + "\n",
        encoding="utf-8",
    )

    # 3. Claude (shared projects/ + $HOME/.claude.json accountUuid)
    cl_root = home / ".claude"
    cl_projects = cl_root / "projects" / "smoke-proj"
    cl_projects.mkdir(parents=True, exist_ok=True)
    (cl_root / ".claude.json").write_text("{}", encoding="utf-8")
    (home / ".claude.json").write_text(
        json.dumps({"oauthAccount": {"accountUuid": "uuid-smoke-local"}}),
        encoding="utf-8",
    )
    (cl_projects / "s-cl-smoke.jsonl").write_text(
        "\n".join(
            [
                json.dumps(
                    {
                        "type": "system",
                        "sessionId": "s-cl-smoke",
                        "accountUuid": "uuid-smoke-local",
                    }
                ),
                json.dumps(
                    {
                        "timestamp": _iso(recent),
                        "sessionId": "s-cl-smoke",
                        "message": {
                            "id": "m-smoke-1",
                            "model": "claude-opus-5-5",
                            "usage": {
                                "input_tokens": 9000,
                                "output_tokens": 1800,
                                "cache_read_input_tokens": 4500,
                                "cache_creation_input_tokens": 200,
                            },
                        },
                    }
                ),
            ]
        )
        + "\n",
        encoding="utf-8",
    )
    if os.name != "nt":
        cl_extra = home / ".claude-extra"
        cl_extra.mkdir(parents=True, exist_ok=True)
        os.symlink(cl_root / "projects", cl_extra / "projects")
        (cl_extra / ".claude.json").write_text(
            json.dumps({"oauthAccount": {"accountUuid": "uuid-smoke-extra"}}),
            encoding="utf-8",
        )

    # 4. Grok (3h ago only, so Account Detail auto-selects 24h)
    gk_dir = home / ".grok" / "sessions" / "proj" / "s-grok-smoke"
    gk_dir.mkdir(parents=True, exist_ok=True)
    (gk_dir / "usage.json").write_text(
        json.dumps(
            {
                "sessionId": "s-grok-smoke",
                "updatedAt": _iso(three_hours_ago),
                "turns": [
                    {
                        "turnId": "t1",
                        "endedAt": _iso(three_hours_ago),
                        "inputTokens": 150000,
                        "outputTokens": 25000,
                        "cachedReadTokens": 50000,
                        "primaryModelId": "grok-4.7",
                    }
                ],
            }
        ),
        encoding="utf-8",
    )

    # Crew SQLite ledger registering all 4 providers
    db = sqlite3.connect(config / "ledger.db")
    db.executescript(
        """
        CREATE TABLE account_profiles(
            profile_id TEXT, harness_type TEXT, slot_label TEXT, health_status TEXT,
            routing_strategy TEXT, quota_used_pct REAL, reset_at_ms INTEGER,
            total_tokens_consumed INTEGER, consumption_velocity_per_min REAL,
            est_api_value_usd REAL, total_vv_produced REAL, updated_at_ms INTEGER
        );
        """
    )
    rows = [
        ("antigravity-local", "antigravity", "Antigravity Local"),
        ("codex-local", "codex", "Codex Local"),
        ("claude-local", "claude", "Claude Local"),
        ("grok-local", "grok", "Grok Local"),
    ]
    for pid, harness, label in rows:
        db.execute(
            "INSERT INTO account_profiles VALUES (?,?,?,'healthy','least_used',15.0,?,0,0.0,0.0,0.0,?)",
            (pid, harness, label, now_ms + 5 * 3600 * 1000, now_ms - 60000),
        )
    db.commit()
    db.close()


def _verify_png(path: pathlib.Path, min_width: int, min_height: int) -> tuple[int, int]:
    data = path.read_bytes()
    if not data.startswith(b"\x89PNG\r\n\x1a\n"):
        raise AssertionError(f"{path.name}: invalid PNG signature")
    width, height = struct.unpack(">II", data[16:24])
    if width < min_width or height < min_height:
        raise AssertionError(f"{path.name}: unexpected dimensions {width}x{height}")

    # Decompress IDAT chunks and verify the frame isn't blank/solid-color.
    pos = 8
    idat = bytearray()
    while pos + 8 <= len(data):
        length = struct.unpack(">I", data[pos : pos + 4])[0]
        ctype = data[pos + 4 : pos + 8]
        chunk = data[pos + 8 : pos + 8 + length]
        if ctype == b"IDAT":
            idat.extend(chunk)
        elif ctype == b"IEND":
            break
        pos += 12 + length
    raw = zlib.decompress(bytes(idat))
    # Sample bytes across the decompressed image to confirm real rendered variation.
    step = max(1, len(raw) // 8192)
    distinct = len(set(raw[::step]))
    if distinct < 12:
        raise AssertionError(
            f"{path.name}: rendered image appears blank/flat (only {distinct} distinct sample bytes)"
        )
    return width, height


def main() -> int:
    parser = argparse.ArgumentParser(description="Run end-to-end rendered desktop smoke checks.")
    parser.add_argument("--binary", required=True, help="Path to trogdor-desktop binary")
    args = parser.parse_args()

    binary = pathlib.Path(args.binary).resolve()
    if not binary.is_file():
        print(f"ERROR: desktop binary not found: {binary}", file=sys.stderr)
        return 1

    with tempfile.TemporaryDirectory(prefix="trogdor-e2e-") as tmp:
        root = pathlib.Path(tmp).resolve()
        home = root / "home"
        data_dir = root / "data"
        out_dir = root / "captures"
        home.mkdir()
        data_dir.mkdir()
        out_dir.mkdir()
        _build_fixture_home(home)

        scenarios: list[tuple[str, list[str]]] = [
            ("usage-1h-actual", ["--capture-view", "usage", "--capture-timeframe", "1h", "--capture-series-mode", "actual"]),
            ("usage-24h-actual", ["--capture-view", "usage", "--capture-timeframe", "24h", "--capture-series-mode", "actual"]),
            ("usage-24h-rolling", ["--capture-view", "usage", "--capture-timeframe", "24h", "--capture-series-mode", "rolling"]),
            ("usage-7d-actual", ["--capture-view", "usage", "--capture-timeframe", "7d", "--capture-series-mode", "actual"]),
            ("usage-30d-actual", ["--capture-view", "usage", "--capture-timeframe", "30d", "--capture-series-mode", "actual"]),
            ("usage-90d-actual", ["--capture-view", "usage", "--capture-timeframe", "90d", "--capture-series-mode", "actual"]),
            ("usage-1y-actual", ["--capture-view", "usage", "--capture-timeframe", "1y", "--capture-series-mode", "actual"]),
            ("accounts-grid", []),
            ("acct-claude-usage", ["--capture-account", "crew:claude:claude-local", "--capture-account-detail", "usage"]),
            ("acct-grok-usage", ["--capture-account", "crew:grok:grok-local", "--capture-account-detail", "usage"]),
            ("acct-codex-usage", ["--capture-account", "crew:codex:codex-local", "--capture-account-detail", "usage"]),
            ("acct-antigravity-usage", ["--capture-account", "crew:antigravity:antigravity-local", "--capture-account-detail", "usage"]),
            ("flame-fullscreen-calm", ["--capture-flame-fullscreen"]),
            ("flame-fullscreen-wind-left", ["--capture-flame-fullscreen", "--capture-wind", "left"]),
            ("flame-fullscreen-wind-toward", ["--capture-flame-fullscreen", "--capture-wind", "toward"]),
            ("flame-fullscreen-blow", ["--capture-flame-fullscreen", "--capture-stick", "blow"]),
            ("resets-tracker", ["--capture-view", "resets"]),
            ("maestro-fleet", ["--capture-view", "maestro", "--capture-maestro", "connected"]),
            ("policies-maestro", ["--capture-view", "policies-maestro", "--capture-maestro", "connected"]),
            ("settings", ["--capture-view", "settings"]),
            ("status-panel-burn", ["--demo", "--capture-view", "status-panel", "--capture-status-view", "burn"]),
            ("status-panel-resets", ["--demo", "--capture-view", "status-panel", "--capture-status-view", "resets"]),
            ("status-panel-maestro", ["--demo", "--capture-view", "status-panel", "--capture-status-view", "maestro", "--capture-maestro", "connected"]),
            ("status-panel-accounts", ["--demo", "--capture-view", "status-panel", "--capture-status-view", "accounts"]),
        ]

        for name, extra in scenarios:
            png = out_dir / f"{name}.png"
            is_status_panel = name.startswith("status-panel-")
            exp_w, exp_h = (480, 680) if is_status_panel else (1100, 720)
            cmd = [
                str(binary),
                "--data-dir",
                str(data_dir),
                "--capture-home",
                str(home),
                "--capture",
                str(png),
                "--capture-width",
                str(exp_w),
                "--capture-height",
                str(exp_h),
                *extra,
            ]
            proc = subprocess.run(cmd, capture_output=True, text=True, timeout=60, check=False)
            combined = f"{proc.stdout}\n{proc.stderr}"
            if proc.returncode != 0:
                print(f"FAIL [{name}]: exit {proc.returncode}\n{combined}", file=sys.stderr)
                return 1
            if "0 outside viewport" not in combined:
                print(f"FAIL [{name}]: layout overflow or missing viewport report\n{combined}", file=sys.stderr)
                return 1
            w, h = _verify_png(png, exp_w, exp_h)
            print(f"PASS [{name}]: {w}x{h}, 0 outside viewport")

    print(f"All {len(scenarios)} end-to-end rendered desktop smoke checks passed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
