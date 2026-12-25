# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

The release workflow attaches this file as the GitHub Release body
(`body_path: CHANGELOG.md` in `.github/workflows/release.yml`).

## [Unreleased]

## [0.1.16] - 2026-12-25

### Fixed

- **Maestro Codex account switching & system-default reconciliation (`src/shim.rs`, `src/maestro.rs`, `src/desktop/main.rs`, `src/cli.rs`):**
  - Added backward-compatible `manual_pin` provenance to `MaestroAgentRoute` so manual system-default switches (`Set as system default` / `trogdor shims use` / `clear`) automatically release stale auto-switched Maestro per-agent routes for that provider while preserving explicit manual per-agent pins and `auto_switch: false` opt-outs.
  - Added parent-agent route inheritance for synthetic Maestro Auto Run (`<agent_id>-batch-<digits>`) and history synopsis (`<agent_id>-synopsis-<digits>`) caller IDs.
  - Reloaded `maestro_fleet` on system-default changes and added bounded post-switch resumption (up to 4 recently active unpinned agents) for Maestro Auto Runs paused on verified quota/usage limits.
- **Private account readiness & embedded monitor resilience (`src/desktop/handoff.rs`, `src/service.rs`):**
  - Prevented stale SQLite `observations` rows from overriding strictly newer confirmed direct quota in `handoff_candidates()`, unblocking automatic handoffs and Maestro auto-switches when a private account resets while keeping disabled, unconfirmed, and stale accounts fail-closed.
  - Hardened `service::monitor_owned` to survive transient SQLite tick/reconcile errors with rate-limited warnings instead of terminating the embedded monitor thread permanently.
- **Large Codex session archive rollover (`src/shim.rs`):**
  - Replaced the 1,024-entry arbitrary-order Codex session scan with O(1) UUIDv7 `YYYY/MM/DD` (±1 day) lookup plus a newest-first bounded DFS fallback (32,768 entries) with strict symlink rejection, restoring cross-account rollover and session-alias verification on profiles with 10k+ rollouts.

## [0.1.15] - 2026-12-21

### Added

- **Opt-in Background session keep-alive (`Settings → Refresh rates`):**
  - Added `DesktopPreferences::auto_refresh_sessions` (off by default; strictly disabled in `--demo` and `--capture`) with a WCAG-verified checkbox and `Manual` / `Auto (~55m)` status pill under **Settings → Refresh rates**.
  - Added sandboxed headless Antigravity session refresh (`src/quota/native_antigravity.rs`) that invokes the real non-shim `agy --no-server usage --json` ~5 minutes before a 60-minute OAuth token expires (or on a pending refresh token) with closed stdio, `BROWSER=/usr/bin/false`, `NO_BROWSER=1`, `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1` when file storage is present, ephemeral `0700` cwd, 15s deadline, Unix process-group reaping, Windows `CREATE_NO_WINDOW`, 15-minute per-account cooldown, and strict HTTP 429 precedence — zero terminal windows, browser popups, Keychain prompts, or LLM spend — then immediately re-verifies quota via Trogdor's read-only HTTPS reader.

## [0.1.14] - 2026-12-21

### Fixed

- **Orphaned isolated macOS Keychain self-healing (`src/profiles.rs`):**
  - Distinguished `errSecAuthFailed` (`OSStatus -25293`) during legacy empty-passphrase migration and unlock from transient I/O or user login Keychain ACL errors.
  - When an isolated profile `login.keychain-db` is encrypted with a lost or mismatched CSPRNG passphrase (either missing from user login Keychain with `-25300` or failing both stored-secret unlock and empty-passphrase migration with `-25293`), Trogdor now persists a fresh secret first (failing closed if login Keychain is unavailable), quarantines the unrecoverable file to a single `0600` `login.keychain-db.orphaned` backup (rejecting symlinks), and initializes a fresh unlocked isolated keychain with shared `trogdor`/`trogdor-desktop` ACLs so sign-in recovers cleanly instead of dead-ending.

## [0.1.13] - 2026-12-21

### Added

- **Stats & Records page (`src/desktop/stats.rs`):**
  - Added a dedicated **Stats** navigation tab with three views: **Overview**, **Celebrations (Hall of Fame)**, and **Event Log**.
  - Persists all-time observed token burn records across five horizons (**peak/min, peak/hour, peak/day, peak/week 7d, and peak/month 30d**), plus all-time totals, API equivalent value, cache savings, active days, and best coding streak in `MilestoneRecords`.
  - Renders a 16-week thermal Burninator heatmap, 12-month burn trajectory bar chart, GPU provider-share `DonutChart`, static frozen Burninator streak hearth (`0` idle CPU ticks), and `Fleet & Efficiency` KPI well.
  - Tracks lifetime stats for all 11 celebrations (`1M+ Burnination Splash` + all 10 `CelebrationKind`s) with unlocked status, hit counts, first/last hit timestamps, peak burn, max accounts/Maestro agents, 1-click Replay/Preview, and a chronological Event Log capturing live burn pace, accounts ready/monitored, providers active, Maestro agents running/total, and coding streak at trigger time.

### Changed

- **Desktop GUI, onboarding & celebration wiring polish:**
  - Elevated the 4-step Setup Wizard (`Tools -> Import -> Accounts -> Routing`) with a focused full-canvas layout, clickable pill stepper, scroll-safe rail cards, tactile `80/85/90/95%` threshold presets, welcoming empty states, and WCAG-verified high-contrast checkbox/input/pick-list primitives across all 5 themes.
  - Wired all 10 milestone celebrations cleanly during live usage (`ThermalConvection` 100k+ rising edge, `PlasmaOverdrive` 5M+ rising edge, `IgnitionRelay` on One-Click Continue handoffs, and a bounded 1-slot priority `pending_celebration` focus-return queue with per-kind cooldown guards).

### Fixed

- **macOS Keychain `-25293` ACL recovery on rebuilds:** Added interactive TTY fallback retry on `-25293`/`-25308` and shared `trogdor`/`trogdor-desktop` `SecAccess` ACLs when reading/storing isolated profile keychain secrets.
- **Record text sanitization & stats accuracy:** Stripped full ANSI CSI/OSC escape sequences and bidi overrides in `sanitize_record_text`, fixed `WindowSummary::cache_hit()` percentage formatting in `Fleet & Efficiency`, and added compact `B`/`T` token formatting across Stats cards and charts.

## [0.1.12] - 2026-12-20

### Fixed

- **Maestro seamless switching, Homebrew PATH discovery, turns LRU & AutoRun resume:**
  - Allowed Apple Silicon Homebrew `0775` group-writable bin directories (owned by `root` or the current user) in `is_trusted_maestro_path_dir` so `node` / `maestro-cli` discovery succeeds instead of failing closed with all agents marked busy.
  - Evicted stale inactive entries in `record_maestro_turn` when `maestro-turns/` hits its 512-file ceiling so new Maestro agents retain turn liveness and AutoRun tracking.
  - Added post-switch `auto-run-status` check and automatic resume strictly for verified quota/rate/usage-limit paused Maestro AutoRun playbooks after switching to a healthy account.
- **macOS isolated Keychain hygiene:** Restored the user Keychain search list after isolated profile keychain creation, switched passphrase deletion to metadata-only `SecItemDelete` without decrypt prompts, cleaned up passphrases on profile removal/uninstall/reset, and added `IsolatedKeychainGuard` across tests.
- **Desktop performance, UI/UX, WCAG contrast, shaders & tray/AppKit safety:**
  - Eliminated UI-thread syscalls, memoized snapshots and burn charts, enforced fail-closed routing, and supported 20-account scale without frame stalls.
  - Fixed Setup Step 4 cross-provider fallback for 2-provider setups, aligned status-bar gauge polarity across Resets/Maestro/Accounts, fixed probability bar fills, enforced `>= 4.5:1` / `>= 7.0:1` WCAG contrast across all 5 themes, guarded `reset_at == Some(0)` against 1970 dates, hardened D-Bus/Win32/AppKit tray liveness and cleanup, and stabilized WGSL fluid shaders with fixed-timestep clamping and `tanh` overflow guards.
- **Runtime, telemetry & supply-chain hardening:**
  - Hardened Antigravity ACP multiplexing, Maestro CLI boundaries, safe uninstall/reset, quota probes, non-blocking monitor, Crew telemetry integrity, and usage scanner bounds.
  - Hardened updater Ed25519 signature verification, PQC TLS (`aws-lc-rs`), OS keyring handling, CI signing, and platform installers.
  - Hardened harvest git/redaction guards, isolated profile keychains with CSPRNG passphrases, shim `HOME` isolation, and SQLite transactional `Store` boundaries.

## [0.1.11] - 2026-12-10

### Added

- **10 Trogdor GPU milestone celebrations & Settings preview gallery:** Every
  milestone celebration features the real GPU-textured Trogdor hero dragon
  (`icon::HERO_SPLASH`), live 2D GPU Navier-Stokes dragon fire, medieval dragon
  props, and animated AI token pills (`MedievalTokenSceneWidget`), with
  **Milestone animations** (`Full` / `Subtle` / `Off`), **Dragon Breath hearth
  (twin plumes)** toggle, and an interactive 10-scene **Milestone animation
  previews** gallery in **Settings → Appearance & fire**:
  - **Thatched-Roof Token Cottages** (`100M` / `1B` / `10B` cumulative tokens)
  - **Olympic PR Lift · Personal Best** (`250k+` new peak tok/min record —
    Trogdor driving up on an IWF hardwood & rubber lifting platform, locking out
    a loaded whipping Olympic barbell with competition bumper plates and locking
    collars in his beefy fist while spraying flames everywhere, followed by all
    3 pure-white Olympic judges' lights and `GOOD LIFT! / 3 WHITE LIGHTS`)
  - **Dragon Inferno** (`5M+` tok/min volcanic firestorm)
  - **Dragon Reborn · 100% Quota** (exhausted account resetting back to 100%)
  - **Dragon Torch Relay** (non-blocking seamless account switch / Maestro
    rollover between medieval stone castle towers)
  - **Castle Signal Braziers** (non-blocking multi-turret weathered cut-stone
    medieval fortress castle with gothic portcullis gatehouse, fluttering
    pennants, and 7 sculpted wrought-iron tripod cauldron braziers lighting
    sequentially when all configured accounts verify online)
  - **Dragon's Token Hoard** (non-blocking stacked 3D-beveled 24k gold bullion
    ingots, 26 milled dragon-V gold coins, and 9 faceted glistening diamonds,
    rubies, emeralds, sapphires, and amethyst when new banked reset credits are
    discovered)
  - **Dragon's Hearth Reign** (`7d` / `30d` / `100d` streak hearth tier upgrade)
  - **Burninator's Hearth Draft** (`100k+` tok/min live burn convection)
  - **Forge Bellows Reignited** (rate-limit cooldown cleared on a blacksmith
    anvil shattering a charred `429` shackle token)
- **Full 5-theme fire parity across celebrations:** Replaced binary light/dark
  fire coloring with the exact 5-theme `theme_mode` palettes from
  `burnination.wgsl` and `flame.wgsl` (**Graphite**, **Paper**, **Midnight**,
  **Dre-Synth**, and **Pedurple**) across Navier-Stokes dragon fire, local
  flames, braziers, stone/iron firelight bounce, scale rim lighting, bicep flex
  arcs, and token/HUD accents while preserving `>= 7.0:1` WCAG AAA HUD
  contrast, Tier 2/3 non-blocking click-through, `Esc` dismissal, reduced-motion
  cards, and 0% idle animation CPU.
- **Hearth streak tiers, burn-chart convection & Dock/tray ember pulses:** Added
  streak-tiered hearth flame scaling (`7d Embers`, `30d Golden Core`, `100d
  Dragon Breath`), Usage burn-chart thermal convection shimmer, and 1.5s
  Dock/tray ember pulses on live milestones.

## [0.1.10] - 2026-12-08

### Added

- **Dual-mode Maestro seamless session rollover:** Automatically selects native
  `MAESTRO_SESSION_ROLLOVER=1` handshake (Option 1 — emitting a pre-exec
  `maestro_session_rollover` v1 JSON control frame and stripping stale resume
  args with compacted handoff context) when supported by the running Maestro
  instance, and falls back to locked (`fs2`), mode-`0600`, symlink-safe,
  LRU-capped session-ID aliasing (`maestro-session-aliases.json`) plus an
  unbuffered line-by-line streaming JSON proxy (Option 2 — 4 MiB line cap,
  field-scoped session/conversation ID rewriting, signal forwarding, fail-closed
  `BrokenTarget` handling) on stock Maestro so open tabs never emit session
  resume failure warnings after an account switch.
- **Installed Maestro capability detection & CLI status:** Added a bounded
  read-only stream probe in `src/maestro.rs` (64 KiB overlapping chunks, 32 MiB
  cap, zero subprocesses, `app.asar` untouched) and surfaced rollover mode in
  `trogdor shims maestro status` (human-readable `Rollover:` line and JSON
  `rollover_mode` / `rollover_label` fields).

## [0.1.9] - 2026-12-07

### Added

- **Frequent standby account check-ins:** Changed default standby quota refresh
  interval to **30 minutes** (configurable from **5 minutes to 24 hours** via
  `5m`, `15m`, `30m`, `1h`, `6h`, `24h` presets in **Settings → Refresh rates**)
  to keep connected standby accounts fresh.
- **Auth-file change detection & proactive CLI re-auth banner:** Automatically
  detects regular-file mtime updates on provider auth files (ignoring symlinks)
  to immediately re-probe quotas after sign-in, and surfaces a compact
  **Re-auth (Launch CLI)** banner above `#workspace` for accounts needing
  re-authentication (excluding transient HTTP 429 cooldowns and macOS Keychain
  ACL prompts).

### Fixed

- **Shared Claude transcript scanner cap:** Lifted local usage scanner ceilings
  from 4,096 / 512 files to **`12,288` total files and `4,096` files per
  provider** (`50,000` directory entries per source) so accounts sharing
  `~/.claude/projects` are not starved during historical attribution.

## [0.1.8] - 2026-12-07

### Fixed

- **Inactive Claude quota checks & per-account stats attribution:** Fixed quota
  refreshing, local cache reconciliation, and shared-log `accountUuid` stats
  attribution for inactive Claude profiles.
- **Accounts & Providers navigation reset:** Clicking **Accounts** or
  **Providers** in the top navigation bar now consistently returns from account
  or provider detail views to the main grid.

## [0.1.7] - 2026-12-05

### Added

- **Per-account reset credits across providers:** Added read-only per-account
  reset-credit fetching and parsing for **Claude**
  (`GET /api/oauth/usage?cedar_ember=1&skip_spend=1` plus `.claude.json`
  fallback), **Antigravity** (`retrieveUserQuotaSummary` `bankedResets`),
  **Codex** (`wham/rate-limit-reset-credits` + `wham/usage`), and **Grok**
  embedded reset credits, surfaced on account cards, **Limits**, and **Resets**.

## [0.1.6] - 2026-12-05

### Fixed

- **Isolated `HOME` host Docker & toolchain inheritance:** Preserved host
  `DOCKER_CONFIG`, `DOCKER_HOST` (capped at `<= 103` bytes for macOS
  `sun_path`), `RUSTUP_HOME`, `CARGO_HOME`, and `GIT_CONFIG_GLOBAL` (rejecting
  symlinks) when launching Antigravity, Grok, or Gemini in an overridden `HOME`
  profile.

## [0.1.5] - 2026-12-05

### Added

- **Headless Maestro rollover & account ID normalization:** Added seamless
  cross-account session rollover for headless Maestro runs, flat
  `data_dir/profiles/<name>` profile discovery, and shared lowercase account ID
  normalization (`normalize_account_id`) across Accounts inline Add Account,
  Setup Wizard, and `trogdor add`.

### Fixed

- **Antigravity launch, sign-in & quota diagnostics:** Added 60-minute
  refresh-pending handling, clearer macOS Keychain `-25293` diagnostics, and
  distinct **Limits** guidance for signed-in private accounts returning HTTP
  403 or waiting for CLI sign-in.

## [0.1.4] - 2026-12-05

### Added

- **Inline `+ Add account` on Accounts:** Added an inline account creation and
  sign-in panel directly on the **Accounts** tab (available in both Crew and
  standalone modes) alongside `trogdor verify-auth`.
- **Dual-window quota headlines & provider resets:** Displayed both 5-hour and
  weekly remaining percentages on account tiles along with provider reset
  credit cards in **Limits**.
- **Reset System (`trogdor reset-system`):** Added `trogdor reset-system`
  (`--dry-run`, `--keep-extra-profiles`, `--keep-keychain`, `--yes`, `--json`)
  and **Settings → System shims → Reset system (fresh single-account baseline)**
  to revert multi-account artifacts while leaving native single-account logins
  untouched.
- **Hidden macOS `--capture` policy lock:** Locked macOS `--capture` mode to
  `NSApplicationActivationPolicy::Prohibited` so automated GPU captures never
  create Dock icons or steal window focus.

## [0.1.3] - 2026-12-04

### Added

- **High-resolution GPU charts across all 6 timeframes:** Replaced legacy bar
  renders with wgpu `charts.wgsl` across **`1h`** (`15s × 240`), **`24h`**
  (`1m × 1440`), **`7d`** (`15m × 672`), **`30d`** (`1h × 720`), **`90d`**
  (`6h × 360`), and **`1y`** (`1d × 365`) with immutable wall-clock **Actual**
  and **Rolling avg** views.
- **Unified opaque tooltip system:** Routed every desktop tooltip through
  `appearance::tip`, `appearance::tip_styled`, and `appearance::hint` (100%
  opaque surface, border, drop shadow, viewport snapping, `>= 7.0:1` WCAG AAA
  contrast across all 5 themes, enforced by unit tests).

## [0.1.2] - 2026-12-04

### Added

- **4-view status-bar / tray switcher:** Expanded the status panel (`Token
  burn`, `Resets`, `Maestro`, and `Accounts` screens) with a persisted
  **Default menu-bar/system-bar display** selector in **Settings → Appearance &
  fire** and cross-platform tray modules (`menu.rs`, `status_panel.rs`,
  `status_window.rs`, `tray_linux.rs`, `tray_windows.rs`).

## [0.1.1] - 2026-12-04

### Added

- **Reset Tracker & Predictor (`Resets` tab):** Added a dedicated **Resets**
  top-level tab tracking personal reset countdowns, banked reset credits,
  advisory public reset feeds (`claude-resets.com`, `codex-reset.com`, plus
  reference links to `antigravityreset.com` and `costgoat.com/resets`), and
  opt-in expiring-quota harvest (`policy.reset_predictor_harvest`).
- **Maestro Fleet & Between-Turns Switching (`Maestro` tab & `Policies →
  Maestro`):** Added the **Maestro** top-level tab (`Agents`, `Provider Shims`,
  `Switch History`), per-agent routing (`maestro-agent-routes.json`,
  `maestro-turns/`, `maestro-switch-history.json`), `trogdor shims maestro
  agents [--json]` and `clear-route <agent_id>`, and 2-step cross-provider
  switch confirmation.
- **Fullscreen Usage flame mode & 3D wind physics:** Added fullscreen hearth
  flame mode on **Usage** with a 3D spherical wind compass and click-hold /
  drag breeze interaction, plus an interactive playback timeline scrubber in
  **Settings → Music**.
- **Isolated macOS per-profile keychain bootstrap & Claude `Shared login`
  detection:** Bootstrapped isolated per-profile macOS keychains for overridden
  `HOME` profiles and surfaced `"Shared login"` warnings when multiple Claude
  profiles share the same `accountUuid`.

### Fixed

- **4-provider quota telemetry & build-gate tests:** Restored Grok 2.0+
  Cursor-backed quota (`api2.cursor.sh/.../GetCurrentPeriodUsage`) and usage
  telemetry, native Claude cache handling, Codex quota/usage checks, and
  Antigravity multi-account fairness (keeping disabled `gemini-5h` when
  `gemini-weekly` remaining is `<= 5%`), backed by `tests/provider_telemetry.rs`.

## [0.1.0] - 2026-12-03

Initial Trogdor baseline — a local desktop monitor and router for AI
command-line accounts built in Rust/Iced + wgpu.

### Added

- **Desktop app (`trogdor-desktop`) and CLI (`trogdor`)** sharing one library,
  with five themes and per-theme flame palettes (**Graphite**, **Paper**,
  **Midnight**, **Dre-Synth**, **Pedurple**), two bundled original soundtrack
  tracks (**Burnished Grove** and **Dragon of the Build Forge**), and Burninator
  Ink artwork.
- **Crew compatibility & standalone routing:** Auto-detects Crew on first
  launch with a persisted **Crew mode ON/OFF** toggle; standalone mode provides
  the **4-step Setup Wizard** (`1 Harnesses`, `2 Discover`, `3 Accounts`,
  `4 Routing`), isolated account creation/import, explicit **Launch CLI** and
  macOS **Launch desktop** launchers, and reversible local account removal.
- **System-wide CLI shims & Maestro overrides:** `trogdor shims
  install|status|fix-path|use|clear|uninstall` and `trogdor shims maestro
  status|enable|disable` with Drain-then-Flip hysteresis and
  `TROGDOR_BYPASS_SHIM=1`.
- **In-process quota monitoring & OpenRouter observer:** Bounded HTTPS probes
  (at most 4 concurrent) for Codex, Claude (with isolated native Claude
  fallback on desktop), Antigravity, Grok, and OpenRouter, plus
  observation-only Gemini and Copilot adapters, smart limit-alert suppression,
  and per-provider refresh rate controls.
- **One-click Continue & durable managed handoffs:** Harvested workspace
  context preview, **Hybrid Smart Summary** and token compaction, Ollama local
  handoffs, `trogdor chat` / `trogdor context` with reviewed cross-provider
  approvals, and unified **Policies**.
- **Platform installers, clean-revert uninstall & in-app updates:** macOS
  `.dmg` + `.app`, Linux `install.sh` / `uninstall.sh`, Windows `install.ps1` /
  `uninstall.ps1`, `trogdor uninstall`, and `trogdor update check|install` with
  `SHA256SUMS` verification and opt-in RC update channel (`--channel rc`).

### Security

- Quota monitoring sends no inference requests and never writes secrets into
  logs or snapshots; unknown or stale quota never authorizes automatic routing.
- Private Unix files use mode `0600` and directories mode `0700`; storage paths
  reject symlinks and Windows reparse points; updater verifies `SHA256SUMS`,
  rejects archive path escapes, and validates macOS bundle identifier
  `dev.trogdor.desktop`.

[Unreleased]: https://github.com/openasocket/Trogdor/compare/v0.1.16...HEAD
[0.1.16]: https://github.com/openasocket/Trogdor/compare/v0.1.15...v0.1.16
[0.1.15]: https://github.com/openasocket/Trogdor/compare/v0.1.14...v0.1.15
[0.1.14]: https://github.com/openasocket/Trogdor/compare/v0.1.13...v0.1.14
[0.1.13]: https://github.com/openasocket/Trogdor/compare/v0.1.12...v0.1.13
[0.1.12]: https://github.com/openasocket/Trogdor/compare/v0.1.11...v0.1.12
[0.1.11]: https://github.com/openasocket/Trogdor/compare/v0.1.10...v0.1.11
[0.1.10]: https://github.com/openasocket/Trogdor/compare/v0.1.9...v0.1.10
[0.1.9]: https://github.com/openasocket/Trogdor/compare/v0.1.8...v0.1.9
[0.1.8]: https://github.com/openasocket/Trogdor/compare/v0.1.7...v0.1.8
[0.1.7]: https://github.com/openasocket/Trogdor/compare/v0.1.6...v0.1.7
[0.1.6]: https://github.com/openasocket/Trogdor/compare/v0.1.5...v0.1.6
[0.1.5]: https://github.com/openasocket/Trogdor/compare/v0.1.4...v0.1.5
[0.1.4]: https://github.com/openasocket/Trogdor/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/openasocket/Trogdor/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/openasocket/Trogdor/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/openasocket/Trogdor/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/openasocket/Trogdor/releases/tag/v0.1.0
