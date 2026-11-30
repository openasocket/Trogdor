# Trogdor

A desktop usage monitor for AI command-line accounts, with optional standalone routing.

The desktop uses one Rust/Iced process for its window, monitoring and bundled music. Closing it stops its monitor and soundtrack. Native CLI sessions remain separate processes.

This is a **developer preview**. On first launch, detected Crew is the default routing owner. **Crew mode ON/OFF** in the header, Routing or Settings switches between Crew compatibility and Trogdor standalone, and saves the choice. Standalone mode enables private account setup, imports and routing for new CLI launches or managed conversation turns. Managed conversations preserve context across accounts and approved providers. Existing processes stay pinned; ambiguous failed work is never automatically replayed.

## Run the desktop

Install a current stable Rust toolchain, then build the desktop:

```sh
cargo build --locked --features desktop --bin trogdor-desktop
cargo run --features desktop --bin trogdor-desktop
```

Linux builds need the X11/Wayland development libraries listed in `.github/workflows/ci.yml`. Windows provider launching currently requires native `codex.exe` / `claude.exe` executables on PATH; npm `.cmd` shims are deliberately not executed through a shell. The desktop executable also accepts CLI subcommands; no sibling executable is required. The separate `trogdor` CLI remains available for terminal-only installations.

The app opens on Accounts. In standalone mode, **Setup / import** opens a three-step wizard: discover/import accounts, create profiles and sign in, then choose provider order and routing thresholds. The app also lets you inspect allowances and burn, edit daily budgets, pause accounts, and start/stop the monitor. Native sign-in currently happens in your terminal. Successful profile creation alone does not enable automatic routing.

## Crew compatibility and live usage

The header always names the selected mode. In Crew mode it also distinguishes a
running Crew process, stopped Crew, and unconfirmed runtime status. Process presence
is not a router-health check. macOS and Linux use in-process OS metadata; Windows
currently reports runtime unconfirmed. No process helper is launched.

Turning the switch off gives **Trogdor ownership of account selection and context
handoffs for its managed conversations**; turning it on observes Crew's existing
setup. Trogdor applies its own thresholds and strategy to eligible private profiles
before each turn, then carries the saved conversation to the selected account.
The header distinguishes account setup needed, a stopped monitor, paused routing,
waiting for capacity and operational handoff ownership. **Connect accounts** opens
setup/import when the managed pool is empty. Seeing a Crew account in monitoring
does not make it a Trogdor routing account; importing remains an explicit action.

**This controls Trogdor's integration, not a global Crew
on/off setting.** It never shuts down Crew, changes shared aliases, or migrates
running sessions. If selected Crew disappears, Trogdor stays in Crew mode and shows
its availability; it never silently takes over. Mode changes wait for current
actions and unsaved edits, and failed saves retain the previous mode.

The saved selection is per Trogdor data directory. `--standalone` and `--crew-dir`
override it for a launch; an explicit UI switch saves the newly selected engine.
CLI mutations still require `--standalone` on Crew systems, independent of the UI.

Crew detection checks its config/desktop ledgers and registry metadata before starting any private monitor. Trogdor reads private snapshots of both ledgers and the original Codex, Claude, Grok, Antigravity and Gemini usage files. Known Crew shared-log links are resolved within approved roots. Accounts for all eight Crew harness types remain visible; OpenCode, Pi and Copilot currently have ledger-only coverage, matching Crew’s collector.

**Usage** provides account/provider filters, a 60-minute burn chart, seven daily buckets, prior-period comparisons, token composition, cache hit/savings, model totals and clearly labeled API-equivalent estimates. **Accounts** puts Crew and private Trogdor accounts on one searchable grid that fits as many tiles as the available window allows, paging only when needed. Tiles show burn and a quota gauge; local accounts expand directly to **Limits & balance**, with large used/remaining gauges and reset timing for each reported window. Missing windows are labeled unavailable, and stale observations use muted gauges. Usage, Models and Details remain on the same page. OpenRouter keeps its balance/model picker first, with separate credit and API-key budget charts under Limits. Both inventories remain visible in either routing mode. **Routing** and **Handoffs** observe Crew’s existing decisions. Shared usage without confirmed ownership stays at provider level, counted once.

**Providers** groups the complete account inventory by provider in either routing mode.
Select a provider to see burn, velocity, source coverage and account allowance links.
Crew/native and private Trogdor totals stay separate because imported histories can
overlap. Provider colors follow Crew’s brand-inspired palette, adjusted for readable
contrast in Graphite, Paper and Midnight. Quota tiles distinguish current, stale and
unavailable readings; local budgets never appear as provider subscription allowance.

With Crew mode off, **Handoffs** shows Trogdor's own context transfers and account
decisions. Each transfer records the source/destination account and provider,
conversation, prior-turn count, context bytes and outcome. **Review context** opens
that conversation's saved workspace and history without discarding an unsent draft.

**OpenRouter** appears first in Accounts with its account credit balance on the tile.
Click it to open **Balance & models**, which shows account credit, the API key budget
and a searchable dropdown containing the full available-model catalog. Select a model
to see its ID, context size and input/output pricing; selection only changes the displayed
details. A verified null key limit is labeled **No key cap**;
account credits remain a separate, shared balance. Public-catalog fallbacks are marked
unconfirmed for the configured key. Trogdor reads the existing Crew/environment
credential for current-key spend, account credit balance, limits and a searchable
model catalog with prices and context lengths. Metadata refreshes every minute by default;
live spend intervals appear after two successful observations. Historical model
analytics requires OpenRouter management access; otherwise only published Crew
attempts can supply model history. The UI labels missing permissions, stale data,
credential source and the difference between available models and measured use.
No inference requests or credential writes are made by this observer.

Local usage reads run every five seconds by default, off the UI thread. Cold scans index bounded history over successive refreshes; partial coverage is labeled. Unchanged files are cached and new records are read incrementally. Trogdor reads native session logs for usage, minute/day charts, model activity and cost analysis, and reads provider quota APIs inside the same process. Optional Crew export diagnostics remain available with `crew-status`; [parity status](docs/crew-parity.md) describes deployment and provider limits. Trogdor owns quota collection in both routing modes; existing Crew publications remain an optional read-only source with their original timestamps. Monitoring never starts a provider CLI, MCP server, or browser. Reads are bounded to four concurrent adapters and refresh every 45 seconds by default. Use `trogdor local-status` to inspect this independent feed.

**Settings → Refresh rates** lets you select any monitored provider and save its own
local-usage and quota/API intervals. Local usage accepts 1–3,600 seconds; native
quota checks accept 15–86,400 seconds; OpenRouter API reads accept 60–86,400 seconds.
For example, set Codex local usage to 1 second and OpenRouter API reads to 600
seconds. OpenCode and Pi expose local usage only because they have no native quota
adapter. OpenRouter local usage reads optional Crew model-use records without HTTP.

Changes persist and apply without restarting. Running checks finish normally;
slower quota/API requests do not block local usage scans. **Refresh** checks on
demand while preventing overlapping work. Longer intervals do not renew old
observation timestamps or extend routing freshness: stale quota cannot authorize
routing. These preferences control Trogdor, including its standalone monitor;
they do not alter Crew’s own refresh schedule.

```sh
target/debug/trogdor-desktop crew-status
target/debug/trogdor-desktop crew-status --watch
target/debug/trogdor-desktop openrouter-status
target/debug/trogdor-desktop --standalone
```

## Music and packaging

**Settings → Music** controls playback, track and volume. Burnished Grove loops by default at 20% volume; Dragon of the Build Forge is the alternate theme. Both original MP3s are compiled into the executable and need no download, network connection or external player. Music, theme, motion, fire stages and menu-bar preferences persist locally. Preview captures are silent.

```sh
cargo build --locked --release --features desktop --bins
python3 scripts/bundle-macos.py --binary target/release/trogdor-desktop --cli target/release/trogdor --output .local/Trogdor.app --sign - --install
```

`--sign -` is the local ad-hoc signature and install. A public Developer ID (any `--sign` value other than `-`) adds Hardened Runtime, a secure timestamp, and `scripts/entitlements-macos.plist`. Release outputs are `--archive` (`trogdor-<version>-macos-<arm64|x86_64>.tar.gz` containing only `Trogdor.app`), `--dmg`, and `--checksums SHA256SUMS` (64 hex digits, two spaces, then the asset filename the in-app updater checks). `--notarize` runs `notarytool submit --wait` and `stapler staple`. It reads `APPLE_NOTARY_KEY`, `APPLE_NOTARY_KEY_ID`, and `APPLE_NOTARY_ISSUER`, or `APPLE_NOTARY_APPLE_ID`, `APPLE_NOTARY_PASSWORD`, and `APPLE_NOTARY_TEAM_ID`. The app-specific password is passed as `@env:APPLE_NOTARY_PASSWORD` and is not placed on the command line.

Linux and Windows use that same `SHA256SUMS` line. `scripts/bundle-linux.py` installs into `--prefix` (default `~/.local`): `bin/trogdor-desktop`, optional `bin/trogdor`, `share/applications/dev.trogdor.Trogdor.desktop`, and hicolor icons. `--archive` writes only those paths into `trogdor-<version>-linux-<arm64|x86_64>.tar.gz`. `scripts/bundle-windows.py` fills `--output` with `trogdor-desktop.exe`, optional `trogdor.exe`, and `Trogdor.ico`, then zips those files to `trogdor-<version>-windows-<arm64|x86_64>.zip`. The `<version>` in each filename is the `version` in `Cargo.toml` (currently `0.1.0`). Pass `--exec-path trogdor-desktop` when the Linux desktop entry should stay relocatable.

The in-app updater looks up `trogdor-<version>-<os>-<arch>.tar.gz` on every platform, including Windows (`platform_asset_name` in `src/updater.rs`). `bundle-windows.py --archive` accepts that tar.gz name as well as the `.zip`. The updater does not select the `.zip`.

[`.github/workflows/release.yml`](.github/workflows/release.yml) runs on `v*` tags (the tag must match `Cargo.toml`, so `v0.1.0` for version `0.1.0`) and on `workflow_dispatch`. It runs `cargo fmt --check`, `cargo clippy --locked --all-targets --features desktop -- -D warnings`, and `cargo test --locked --all-targets --features desktop` on macOS, Linux, and Windows, then packages Apple Silicon and Intel macOS (`.tar.gz` and `Trogdor-<version>-macos-<arch>.dmg`), Linux `x86_64` `.tar.gz`, and Windows `x86_64` `.zip` plus the updater `.tar.gz`. The publish job writes one `SHA256SUMS` and opens a draft GitHub Release whose body is [`CHANGELOG.md`](CHANGELOG.md). `dry_run` builds those files with an ad-hoc macOS signature and does not open a release. A real tag signs with `APPLE_DEVELOPER_ID` and notarizes with `APPLE_NOTARY_*` (and `APPLE_CERTIFICATE_P12` on GitHub-hosted runners). [`packaging/homebrew/trogdor.rb`](packaging/homebrew/trogdor.rb) is the Cask template for the arm64 DMG and `Trogdor.app/Contents/MacOS/trogdor`. Its `sha256` line is a placeholder until you copy the DMG digest out of `SHA256SUMS`.

```sh
python3 scripts/bundle-linux.py --binary target/release/trogdor-desktop --cli target/release/trogdor --prefix .local/linux-stage --exec-path trogdor-desktop --archive .local/trogdor-0.1.0-linux-x86_64.tar.gz --checksums .local/SHA256SUMS
python3 scripts/bundle-windows.py --binary target/release/trogdor-desktop.exe --cli target/release/trogdor.exe --output .local/windows-stage --archive .local/trogdor-0.1.0-windows-x86_64.zip --checksums .local/SHA256SUMS
```

## Connect and route

The sections below describe explicit standalone routing. Build `trogdor` with `cargo build`, or substitute `trogdor-desktop` for the CLI. On Crew systems, include `--standalone` before these mutating commands. In PowerShell, executable paths can also be written with `/`; append `.exe` if needed.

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

Ordinary native launches must go through `trogdor run`; context-preserving turns use **Conversation** or `trogdor chat`. An ordinary `codex` / `claude` command continues to use its existing profile. Add a shell alias for `trogdor run codex --` if desired; the app does not rewrite your shell files or native config directories.

Claude and Antigravity use native provider quotas. A local token budget is optional:

```sh
target/debug/trogdor add claude research --daily-token-limit 500000
target/debug/trogdor login research
target/debug/trogdor run claude -- "Review this change"
```

| Adapter | Provider allowance | Local token monitoring | Automatic routing |
|---|---|---|---|
| Codex | Primary and secondary windows from the account usage API | Session JSONL cumulative input/output deltas | Requires successful sign-in and a fresh quota response; any configured local budget must also be measurable |
| Claude | OAuth usage API; reported five-hour/weekly/model windows | Session JSONL, deduplicated message usage including cache | Fresh native quota; any optional local budget must also be measurable |
| Antigravity | AICode quota summary; five-hour and weekly model-group limits | Native brain usage records | Fresh native quota across all reported model groups; managed turns use ACP |

Local usage covers these managed profiles on this machine. It does not measure another computer or a separately used native profile. A local budget is not the provider's subscription allowance. Quota reads make no inference requests, never refresh or migrate credentials, and do not invoke native CLIs. Locked/inaccessible credentials remain unavailable; prior observations retain their original age. Native provider tools are used only for explicit login or managed work.

## Explicit standalone import

Use **Setup / import** or inspect discovery keys with:

```sh
target/debug/trogdor discover
target/debug/trogdor import DISCOVERY_KEY
target/debug/trogdor import DISCOVERY_KEY --name personal --daily-token-limit 500000
target/debug/trogdor budget personal 600000
```

Discovery checks Crew's CLI registry (`CREW_CONFIG_DIR`, otherwise the config
root's `crew/ledger.db`), its desktop registry, and native/managed Codex, Claude and Antigravity
directories. `--crew-dir PATH` selects an additional explicit CLI registry path.
Other detected harnesses are labeled unsupported. Imports are idempotent by
canonical source profile, preserve disabled state and cached quota, and retain
Crew's active preference and initial routing strategy. Cached quota cannot authorize
automatic routing. Existing Trogdor policy is not overwritten by later imports.

Imported Claude accounts require native sign-in confirmation and a local daily
budget. Keychain-only authentication is not copied. Import retains a conservative
24-hour usage baseline; if the old history cannot be read completely, local-budget
routing remains unavailable until that baseline expires. Crew and the original
profiles are unchanged. Native session archives, executable settings and exact
in-memory round-robin positions are not imported.

## Keep context across account and provider changes

Open **Conversation**, name the conversation, choose a project directory separate
from Trogdor's storage, and enter a request. **Review route** shows the destination
and what context it receives; **Confirm & send** rechecks that exact account before
launching. Within-provider rotation carries the same durable history. Enable both
providers and the relevant client/source destinations in Routing to allow fallback.
Existing conversations retain their own provider approvals until explicitly updated.

```sh
target/debug/trogdor policy --providers codex,claude
# Write your request into request.txt, then:
target/debug/trogdor chat work --workspace /path/to/project --prompt-file request.txt
target/debug/trogdor context work
target/debug/trogdor context work --allow-providers codex,claude
```

An explicit `chat --provider claude` starts with Claude if global policy, the
client/source rule and that conversation permit it. Fallback uses their intersection.
Every cross-provider transfer requires explicit review, including first-turn fallback.
The CLI prints a plan and exits 75 without starting provider work when review is
required. Inspect `route PROVIDER --session NAME --client CLIENT`, then repeat
`chat` with `--approve-route 'EXACT_APPROVAL_VALUE'` from that plan. Outdated approvals
are rejected; neither a preview nor an approval reserves capacity. The portable
checkpoint contains requests, responses, account/provider provenance, and reported
tool activity in order. It is passed through stdin to a fresh target session;
historical material is identified as data, not system instructions. This does not
transfer hidden model state, arbitrary native sessions, attachments, or permissions.
The same workspace files remain available. Native tool permission checks still apply.

Trogdor saves the pending checkpoint and handoff receipt in one SQLite transaction
before launching a different account. It marks context delivered only after the
stdin write finishes, and marks the turn completed only with a durable completed
checkpoint. Interrupted transfers require review; reviewed recovery is recorded
separately. The timeline retains 1,000 receipts and displays the latest 30; full
receipts remain in their conversation checkpoints. Initial selection and same-account
continuation are not labeled as account handoffs. A stopped process with a pending
receipt is unconfirmed until its context is reviewed, never proof of completion.

If a turn fails, times out (15 minutes), or is interrupted, its pending checkpoint
blocks replay. Review **saved context** and the workspace, enter a recovery summary,
and choose **Record reviewed recovery**. The CLI equivalent is:

```sh
target/debug/trogdor context work --recover-from reviewed-summary.txt
```

Portable context is capped at 256 KiB, individual input at 64 KiB, and persisted
records at 2 MiB with recovery headroom. Exceeding a limit stops visibly; history is
never silently truncated. Copy/export and summarize into a new conversation when
needed. Closing the desktop during a managed turn can interrupt that turn; the
desktop-owned monitor stops. An explicitly started CLI monitor is independent. Ordinary `trogdor run` keeps native terminal
behavior and **does not transfer conversation context**.

## Routing controls

- **Routing → Providers & client policies** selects global providers and directed destinations for each source provider and client: Trogdor, Maestro, Native CLI and Native desktop. Empty destinations block that source/client. Exclusions apply to explicit account launches too. Managed adapters support Claude, Codex and Antigravity; other provider types remain visible in monitoring.
- Native CLI/desktop and Maestro rules default to the same provider. Enable cross-provider destinations explicitly; cross-provider context still requires exact review. The optional **Review same-provider account changes** rule also applies to managed turns. Ordinary `run` launches one pinned native session and does not migrate it.
- Maestro integrations must invoke Trogdor with `--client maestro`; existing agents are not intercepted. For an external native session, export/copy its context into **Conversation**, choose its client policy, then review the destination before sending. No messages are injected into another application's private session.
- The default threshold is 90% used. Every reported window must be below its effective threshold. `--window` overrides the global threshold for that window; it is not cleared by changing the global value.
- Strategies: `fill-then-switch`, `least-used`, `round-robin`. Manual `switch ACCOUNT` takes priority for the next eligible launch, then the configured strategy resumes.
- Observations expire after 180 seconds by default (`policy --stale-after SECONDS`). A reset timestamp triggers rechecking; it never fabricates a new allowance.
- Unknown/stale accounts do not auto-route. `run PROVIDER --account NAME -- ...` explicitly permits an unverified account, but still rejects known exceeded limits and disabled accounts.
- `run --dry-run` changes no selection, history, or reservation. No available account exits 75. `run --wait` waits for capacity and preserves a clean stdout for the CLI's own output.
- `enable ACCOUNT --enabled false` pauses an account. `policy --paused true` pauses automatic routing.
- `start` starts a separate monitor. `stop` stops it without stopping CLI sessions. `monitor` runs in the foreground; `monitor --once` refreshes once. `refresh` also performs a one-shot observation.

```sh
target/debug/trogdor client-policy native-cli claude --destinations claude --confirm true
target/debug/trogdor client-policy maestro claude --destinations claude,codex,antigravity
target/debug/trogdor client-policy native-desktop codex --block
target/debug/trogdor policy --exclude antigravity
# Advisory next destination from Claude, without a conversation or reservation:
target/debug/trogdor route claude --client maestro --next
```

On macOS, click the **Trogdor dragon** in the menu bar for a visual account panel.
It uses the same Burninator Ink artwork as the console and Dock. Provider-colored
cards show token/spend history, quota or balance gauges, active-account status and
source ownership. Missing and stale readings are labeled; they never look like
fresh capacity. **Open account details** goes directly to that account’s full view.
Scroll through eight accounts per page, then use Previous/Next for the rest.

The panel updates while open, preserving scroll position and keyboard focus when
the selected account remains on the page. The routing owner and provisional next
accounts are visible above the cards; detailed client previews and transfer alerts
follow them. In Crew mode, Crew selects the next account. Previews expire after
15 seconds and never start work. Refresh, Accounts, Routing, Handoffs and Settings
are available directly. Escape, another click on the icon, or an outside click
closes the panel. Disable it in **Settings → Appearance & fire**. The panel and
icon live in Trogdor’s desktop process and close with the app.

Monitoring checks native quota about every 45 seconds by default, with at most four probes in parallel. Local usage scans default to five seconds. Both intervals are configurable independently per provider in Settings → Refresh rates. Limits govern routing decisions, not hard termination or guaranteed spend caps: in-flight work can continue past a threshold. Up to 20 accounts and 20 fresh session reservations are supported. After a machine sleeps, session accounting recovers without killing healthy processes; the count can temporarily omit a process whose reservation could not be restored.

## Desktop workflow and themes

The desktop opens at **1100 × 720** and supports **980 × 640**. Accounts,
Usage, Conversation, Routing, Handoffs and Settings are separate views in standalone mode, with fixed navigation and
status controls. The Accounts grid adjusts rows and columns to its actual available space and hides pagination when all tiles fit. Discovery results and activity are paginated;
there is no whole-window scroll. Only long conversation text scrolls inside its
reading pane. Select an account row to inspect allowances, copy sign-in, set its
budget, pause it, or choose it for the next turn. Account search covers names,
providers, and statuses.

**Setup / import** opens a three-step workspace: discover and select existing
accounts, create/sign in to isolated profiles, then choose routing and context
sharing. Back, Continue, and Close setup stay visible. Import and continue is one
action. Setup cannot be dismissed while an import/create operation is running.
Switching views preserves the conversation draft. Routing edits must be saved
before changing the allowance being edited.

Choose **Graphite** (default dark), **Paper** (light), or **Midnight** (blue dark)
in the header. Theme and animation preferences persist in the selected account
store, independently of routing policy. `--theme graphite|paper|midnight` provides
a one-launch override; changing the picker saves the new choice. Existing account
stores without appearance settings start with Graphite.

## Rendering

The dashboard uses Iced 0.14 and wgpu. Fire is a custom WGSL shader driven by observed token velocity. **Settings → Appearance & fire** configures four increasing thresholds for embers, flames, blaze and full fire (25%, 50%, 75% and 100% intensity). Defaults are 6,250, 12,500, 18,750 and 25,000 observed tokens/minute; intensity rises smoothly between stages. These affect the shader and Dock heat, separately from routing limits. Turning off **Animate token burn** disables continuous window animation. Window animation pauses when unfocused.

The selected identity is **Burninator Ink (option 2)**. Its transparent dragon mark appears beside the theme-colored title, and its icon shows a discrete burn heat level. The original opaque wordmark assets remain available for other uses. Original artwork is in `assets/brand/options/02-burninator-ink/`. OS icons update only when their heat level changes, checked every five seconds: AppKit updates the macOS Dock icon; Iced updates the Windows/X11 window icon. Wayland launcher icons and desktop-specific docks may remain static. Those shell integrations need validation on each target desktop; they are not a portable GPU canvas.

For an isolated sample with no provider activity:

```sh
target/debug/trogdor-desktop --data-dir .local/demo --demo
target/debug/trogdor-desktop --data-dir .local/capture-demo --demo --capture .local/preview.png --theme paper --capture-width 980 --capture-height 640
```

Capture renders an actual hidden Iced/wgpu window, audits the native layout for off-window controls and collapsed pagination, saves PNG, and exits. Capture-only view selectors are available for developer verification; they do not simulate mouse/keyboard interaction. Demo stores are permanently marked and cannot launch providers, log in, or start monitoring. Use another directory for real accounts. Reusing a demo preserves its cached values, including their age; use a new demo directory for fresh sample data.

## Updates

`trogdor update check` reads the latest GitHub release for this version and platform. `trogdor update check --json` prints that result as JSON. `trogdor update install` downloads and verifies the release only after `--yes` or a confirmation typed at a terminal. Neither command runs in a demonstration store. The desktop preference `auto_check_updates` defaults to on. `--demo` and `--capture` leave the saved flag alone and keep background checks off.

**Settings → About** shows the running version and an update status pill. A live launch with the preference on runs one background check and never installs by itself. **Check for updates** repeats that check. **Check automatically on launch** saves the preference. When a newer release exists, **Install & relaunch** replaces a writable macOS `.app` after checksum and code-signature verification; otherwise **Download release** keeps the verified archive in the data directory and **Release notes** opens that release's GitHub page. A small dot on Settings and About marks an available update. `--capture-update-available` draws the available state with no network.

## Storage and verification

Default storage uses the OS per-user application-data directory. `--data-dir PATH` on either binary selects another store. The layout is `state.sqlite3`, `monitor.lock`, `monitor.log`, and `profiles/ACCOUNT/`. On explicit import, Trogdor reads and copies only selected Codex `auth.json`, Claude `.credentials.json` or Antigravity file-token credentials into private profiles. Discovery reads metadata only; snapshots and receipts never contain credential contents. Native config, hooks, plugins and shell templates are not imported. Conversation checkpoints contain private user text and reported tool activity in SQLite; copy/export them only when intended. Directories use private Unix permissions; Windows relies on the per-user directory ACL. Symlinks/reparse points are refused in storage paths, so use a physical local directory.

```sh
cargo fmt --check
cargo test --locked --all-targets --features desktop
cargo clippy --locked --all-targets --features desktop -- -D warnings
```

Tests exercise SQLite concurrency, stale/unknown windows, failed-refresh retention, no-op previews, lease recovery, hostile paths, log parsers, detached monitor lifecycle, and fake CLI argument/exit behavior. See [architecture and Crew decisions](docs/architecture.md) and [verification evidence](docs/verification.md).

Local validation is on macOS. The Linux/macOS/Windows CI matrix is configured but has not yet run remotely. Remaining-provider login/quota smoke tests, signed installers, launch-at-login registration, migration of existing opaque native sessions, additional provider adapters, and Windows/Linux tray runtime checks remain follow-up work. Native tray/status views and reviewed managed-turn handoffs are implemented; live provider continuity still needs validation.

## Removing accounts and Antigravity handoffs

Expand an account on **Accounts**, choose **Remove**, then **Remove from Trogdor**.
Private profiles leave the routing pool immediately. Observed native/Crew accounts
are hidden locally; no provider credential or Crew configuration is deleted.
Running processes retain their profile, and saved conversations remain intact.
**Removed** lists restoration actions. Restored private accounts stay disabled
until explicitly enabled. CLI equivalents are `remove ACCOUNT` and
`restore private:PROVIDER:ACCOUNT` (use `--standalone` with Crew installed).

Antigravity is available in setup and the conversation provider picker. Approve it
in the routing policy and each existing conversation before sharing context. Its
native ACP adapter receives complete prior requests, responses and reported tool
activity at turn boundaries. It uses an isolated HOME and file-token storage.
Interrupted work requires review; arbitrary native/Crew sessions are not taken over.
No Crew install or running process is required for these paths.
