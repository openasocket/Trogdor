# Trogdor

A standalone account monitor and automatic account router for AI command-line tools.

The implementation uses Rust, Iced/wgpu, Tokio, and SQLite. Account monitoring and routing run independently of the desktop window.

This is a **developer preview**. It rotates accounts for **new CLI launches**. Existing processes stay pinned to their original account; failed work is never automatically replayed.

## Run the desktop

Install a current stable Rust toolchain, then build both executables:

```sh
cargo build --locked --features desktop --bins
cargo run --features desktop --bin trogdor-desktop
```

Linux builds need the X11/Wayland development libraries listed in `.github/workflows/ci.yml`. Windows provider launching currently requires native `codex.exe` / `claude.exe` executables on PATH; npm `.cmd` shims are deliberately not executed through a shell. Keep `trogdor` and `trogdor-desktop` together when moving the built binaries.

The app lets you create profiles, copy native sign-in commands, inspect allowances and burn, choose routing policies, pause accounts, and start/stop the monitor. Native sign-in currently happens in your terminal. Successful profile creation alone does not enable automatic routing.

## Connect and route

Use `target/debug/trogdor` below, or add the binary directory to PATH. In PowerShell, executable paths can also be written with `/`; append `.exe` if needed.

```sh
target/debug/trogdor add codex personal
target/debug/trogdor login personal
target/debug/trogdor add codex work
target/debug/trogdor login work
target/debug/trogdor policy --threshold 90 --strategy fill-then-switch
target/debug/trogdor policy --window weekly --threshold 85
target/debug/trogdor start
target/debug/trogdor status
target/debug/trogdor run codex --dry-run
target/debug/trogdor run codex -- exec "Explain this repository"
```

Every managed launch must go through `trogdor run`. An ordinary `codex` / `claude` command continues to use its existing profile. Add a shell alias for `trogdor run codex --` if desired; the app does not rewrite your shell files or native config directories.

Claude supports local token budgets in this preview:

```sh
target/debug/trogdor add claude research --daily-token-limit 500000
target/debug/trogdor login research
target/debug/trogdor run claude -- "Review this change"
```

| Adapter | Provider allowance | Local token monitoring | Automatic routing |
|---|---|---|---|
| Codex | Primary and secondary windows from native `app-server` | Session JSONL cumulative input/output deltas | Requires successful sign-in and a fresh quota response; any configured local budget must also be measurable |
| Claude | Not implemented | Session JSONL, deduplicated message usage including cache | Requires successful sign-in, a configured rolling 24h token budget, and a complete local scan |

Local usage covers these managed profiles on this machine. It does not measure another computer or a separately used native profile. A local budget is not the provider's subscription allowance. Quota probes make no inference requests.

## Routing controls

- The default threshold is 90% used. Every reported window must be below its effective threshold. `--window` overrides the global threshold for that window; it is not cleared by changing the global value.
- Strategies: `fill-then-switch`, `least-used`, `round-robin`. Manual `switch ACCOUNT` takes priority for the next eligible launch, then the configured strategy resumes.
- Observations expire after 180 seconds by default (`policy --stale-after SECONDS`). A reset timestamp triggers rechecking; it never fabricates a new allowance.
- Unknown/stale accounts do not auto-route. `run PROVIDER --account NAME -- ...` explicitly permits an unverified account, but still rejects known exceeded limits and disabled accounts.
- `run --dry-run` changes no selection, history, or reservation. No available account exits 75. `run --wait` waits for capacity and preserves a clean stdout for the CLI's own output.
- `enable ACCOUNT --enabled false` pauses an account. `policy --paused true` pauses automatic routing.
- `start` starts a separate monitor. `stop` stops it without stopping CLI sessions. `monitor` runs in the foreground; `monitor --once` refreshes once. `refresh` also performs a one-shot observation.

Monitoring polls about every 45 seconds, with at most four probes in parallel. The desktop refreshes cached state every two seconds. Limits govern routing decisions, not hard termination or guaranteed spend caps: in-flight work can continue past a threshold. Up to 20 accounts and 20 fresh session reservations are supported. After a machine sleeps, session accounting recovers without killing healthy processes; the count can temporarily omit a process whose reservation could not be restored.

## Rendering

The dashboard uses Iced 0.14 and wgpu. Fire is a custom WGSL shader driven by the five-minute average token rate, reaching full intensity at 25,000 observed tokens/minute. It is separate from quota pressure. Turning off **Animate fire** freezes both animations. Window animation pauses when unfocused.

OS icons use small generated bitmaps at up to four frames/second: AppKit updates the macOS Dock icon; Iced updates the Windows/X11 window icon. Wayland launcher icons and desktop-specific docks may remain static. Those shell integrations need validation on each target desktop; they are not a portable GPU canvas.

For an isolated sample with no provider activity:

```sh
target/debug/trogdor-desktop --data-dir .local/demo --demo
target/debug/trogdor-desktop --data-dir .local/capture-demo --demo --capture .local/preview.png
```

Capture renders an actual hidden Iced/wgpu window, saves PNG, and exits. Demo stores are permanently marked and cannot launch providers, log in, or start monitoring. Use another directory for real accounts. Reusing a demo preserves its cached values, including their age; use a new demo directory for fresh sample data.

## Storage and verification

Default storage uses the OS per-user application-data directory. `--data-dir PATH` on either binary selects another store. The layout is `state.sqlite3`, `monitor.lock`, `monitor.log`, and `profiles/ACCOUNT/`. Credentials remain owned by the provider CLI; Trogdor never reads their contents or includes them in snapshots. Directories use private Unix permissions; Windows relies on the per-user directory ACL. Symlinks/reparse points are refused in storage paths, so use a physical local directory.

```sh
cargo fmt --check
cargo test --locked --all-targets --features desktop
cargo clippy --locked --all-targets --features desktop -- -D warnings
```

Tests exercise SQLite concurrency, stale/unknown windows, failed-refresh retention, no-op previews, lease recovery, hostile paths, log parsers, detached monitor lifecycle, and fake CLI argument/exit behavior. See [architecture and Crew decisions](docs/architecture.md) and [verification evidence](docs/verification.md).

Local validation is on macOS. The Linux/macOS/Windows CI matrix is configured but has not yet run remotely. Real provider login/quota smoke tests, signed installers, launch-at-login registration, in-session handoff, additional providers, and tray menus remain follow-up work.
