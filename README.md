<p align="center">
  <img alt="Trogdor the Burninator, a green dragon breathing fire" src="assets/brand/options/02-burninator-ink/hero.png">
</p>

# Trogdor

**The Token Burninator.** Trogdor (`v0.1.16`) is a local account monitor and router for AI command-line tools. The desktop is one Rust/Iced process for the window, monitoring, and bundled music. Closing it stops that monitor and soundtrack. Native CLI sessions stay separate processes.

Trogdor is not the Homestar Runner game, and it is not Apache Kafka's Trogdor test framework.

On first launch, detected Crew is the default routing owner. **Crew mode ON/OFF** in the header, **Policies**, or **Settings** switches between Crew compatibility and Trogdor standalone and saves the choice. Standalone mode enables private account setup, imports, and routing for new CLI launches or managed conversation turns. **Continue** and managed conversations preserve context across accounts and approved providers. Existing processes stay pinned. Ambiguous failed work is never automatically replayed.

The macOS app is `Trogdor.app`. Its main executable is `trogdor-desktop`, and a release bundle also ships the `trogdor` CLI at `Contents/MacOS/trogdor`. The desktop binary accepts the same CLI subcommands. A terminal-only checkout can build the `trogdor` binary on its own.

Five themes ship with the app, each with its own flame palette: **Graphite** (default dark), **Paper** (light), **Midnight** (blue dark), **Dre-Synth**, and **Pedurple**. The hearth burn shader, all 10 milestone celebrations, the 1M+ tok/min burnination splash, and the Dock/window icon use that theme's fire colors.

Screenshots below are `--demo` captures. They contain sample accounts only.

| Usage · Graphite | Accounts · Dre-Synth |
| --- | --- |
| ![Usage dashboard in Graphite with the Burninator flame at full fire](docs/screenshots/usage-graphite.png) | ![Accounts grid in Dre-Synth with 5h and weekly timers, Codex reset credits, and Claude extra usage](docs/screenshots/accounts-dresynth.png) |
| Settings → System shims · Graphite | Continue · Pedurple |
| ![Settings System shims in Graphite, Active, with the shell reload well and Maestro connected](docs/screenshots/settings-shims.png) | ![Continue view in Pedurple with a harvested context preview and a Codex handoff destination](docs/screenshots/continue-handoff.png) |

## Installation

See the full **[Installation, Setup Wizard & Clean Uninstall Guide](docs/installation.md)** for step-by-step platform instructions, first-run onboarding, and reversible uninstall commands.

Quick overview of release installers and onboarding:

- **macOS:** Open `Trogdor-<version>-macos-<arch>.dmg`, drag `Trogdor.app` onto the `Applications` shortcut inside the disk image, and launch Trogdor.
- **Linux:** Extract `trogdor-<version>-linux-x86_64.tar.gz` and run `./install.sh` (installs into `~/.local`, registers the `.desktop` entry and hicolor icons, updates shell `PATH`, and installs `~/.local/share/trogdor/uninstall.sh`).
- **Windows:** Extract `trogdor-<version>-windows-x86_64.zip` and run `.\install.ps1` in PowerShell (installs to `%LOCALAPPDATA%\Trogdor`, adds User `PATH`, creates a Start Menu shortcut, and registers Windows **Settings → Apps → Installed Apps**). Windows uses native per-launch isolation rather than POSIX CLI shims.
- **First-Run 4-Step Setup Wizard (standalone mode):** Opens automatically on first live launch in Trogdor standalone mode (**`1 Harnesses`** — Harnesses & CLI PATH, **`2 Discover`** — Find your accounts / Choose accounts to import, **`3 Accounts`** — Connect accounts, **`4 Routing`** — Choose your routing → **Save & start monitoring**). If Crew is auto-detected, **Crew mode** starts **ON**; switch **Crew mode OFF** to run or re-run the wizard. Inspect anytime with `trogdor setup-status` (or `--json`).
- **Clean-Revert Uninstall & Reset System:** Preview with `trogdor uninstall --dry-run` and run `trogdor uninstall`, or in-app via **Settings → System shims** → **Clean uninstall (revert system changes)** → **Preview clean uninstall** → optional **Also clear saved default accounts** → **Confirm clean revert** (in-app always preserves the data store; `--purge-data --yes` is CLI-only). To wipe extra isolated multi-account profiles and hashed macOS Claude Keychain entries back to a fresh single-account baseline, use `trogdor reset-system [--dry-run] [--keep-extra-profiles] [--keep-keychain] [--yes] [--json]` or **Settings → System shims → Reset system**. Native provider profiles (`~/.claude`, `~/.codex`, `~/.gemini`, `~/.grok`, `~/.antigravity`) and default Keychain logins are never touched.

### macOS disk image

Check [GitHub Releases](https://github.com/openasocket/Trogdor/releases) for published archives, or build and package locally from source below. Automated public GitHub releases require Apple Developer ID signing and notarization secrets (`.github/workflows/release.yml`); when published, download the DMG for your architecture, open it, and drag `Trogdor.app` onto the `Applications` shortcut inside the DMG. Apple Silicon is the required macOS build; Intel artifacts are included only when that build succeeds. The updater reads the matching `trogdor-<version>-macos-<arch>.tar.gz` from the same release, not the DMG.

### Homebrew Cask

[`packaging/homebrew/trogdor.rb`](packaging/homebrew/trogdor.rb) is the Cask template for the Apple Silicon DMG and `Trogdor.app/Contents/MacOS/trogdor`. It is not a live tap. After the release is published, copy the matching DMG's `SHA256SUMS` digest over the placeholder, update the version if needed, copy the file into a tap, then:

```sh
brew tap <user>/trogdor
brew install --cask trogdor
```

### Build and install the macOS app

```sh
cargo build --locked --release --features desktop --bins
python3 scripts/bundle-macos.py --binary target/release/trogdor-desktop --cli target/release/trogdor --output .local/Trogdor.app --sign - --install
```

`--cli` copies `trogdor` into the bundle. `--install` places `Trogdor.app` in `~/Applications` and links `~/.local/bin/trogdor` at the bundled CLI. `--sign -` is a local ad-hoc signature. Any other signing identity enables Hardened Runtime, a secure timestamp, and `scripts/entitlements-macos.plist`. An Apple Development signature is suitable for local testing; public macOS distribution requires a Developer ID Application identity and notarization.

Release outputs are `--archive` (`trogdor-<version>-macos-<arm64|x86_64>.tar.gz` containing only `Trogdor.app`), `--dmg` (`Trogdor-<version>-macos-<arch>.dmg`), and `--checksums SHA256SUMS` (64 hex digits, two spaces, then the asset filename the in-app updater checks). `--notarize` runs `notarytool submit --wait` and `stapler staple`. It reads `APPLE_NOTARY_KEY`, `APPLE_NOTARY_KEY_ID`, and `APPLE_NOTARY_ISSUER`, or `APPLE_NOTARY_APPLE_ID`, `APPLE_NOTARY_PASSWORD`, and `APPLE_NOTARY_TEAM_ID`. The app-specific password is passed as `@env:APPLE_NOTARY_PASSWORD` and is not placed on the command line.

### Linux and Windows

Build both binaries from source, then package them. Linux needs `libxkbcommon-dev`, `libwayland-dev`, `libx11-dev`, `libxi-dev`, `libvulkan-dev`, and `libasound2-dev` (the same set as [`.github/workflows/ci.yml`](.github/workflows/ci.yml)). Windows provider launches require native `codex.exe` / `claude.exe` executables on `PATH`. npm `.cmd` shims are not executed through a shell.

```sh
cargo build --locked --release --features desktop --bins
python3 scripts/bundle-linux.py --binary target/release/trogdor-desktop --cli target/release/trogdor --prefix .local/linux-stage --exec-path trogdor-desktop --archive .local/trogdor-0.1.16-linux-x86_64.tar.gz --checksums .local/SHA256SUMS
python3 scripts/bundle-windows.py --binary target/release/trogdor-desktop.exe --cli target/release/trogdor.exe --output .local/windows-stage --archive .local/trogdor-0.1.16-windows-x86_64.zip --checksums .local/SHA256SUMS
```

`scripts/bundle-linux.py` installs into `--prefix` (default `~/.local`): `bin/trogdor-desktop`, optional `bin/trogdor`, `share/applications/dev.trogdor.Trogdor.desktop`, and hicolor icons. Pass `--exec-path trogdor-desktop` when the desktop entry should stay relocatable; `--archive` also bundles executable `install.sh` and `uninstall.sh` helpers from `packaging/`. `scripts/bundle-windows.py` fills `--output` with `trogdor-desktop.exe`, optional `trogdor.exe`, and `Trogdor.ico`; `--archive` includes `install.ps1` and `uninstall.ps1` in the `.zip` download while keeping the updater `.tar.gz` binaries-and-icon only.

[`.github/workflows/release.yml`](.github/workflows/release.yml) builds and publishes two channels after the same macOS, Linux, and Windows checks:

| Tag (must match `Cargo.toml` and `Cargo.lock`) | Published result |
| --- | --- |
| `vX.Y.Z-rc.N`, starting at `rc.1` | GitHub prerelease, offered to RC users; never marked Latest |
| `vX.Y.Z`, pointing to a commit on `main` | Stable GitHub Release, offered to stable and RC users |

Set the package version and matching lockfile version, commit, then push the matching tag. Ordinary pushes to `main` and pull requests run validation; they do not invent a version or publish a release. The release stays draft until every required artifact and `SHA256SUMS` has uploaded, then the workflow publishes it automatically. Alpha/beta tags, mismatched versions, off-main stable tags, and missing signing credentials fail before packaging. Both channels require the same public distribution signature and notarization. macOS uses numeric `X.Y.Z` bundle metadata and the Actions run number as its build number; `TrogdorVersion`, the app, CLI, and archives retain the complete `X.Y.Z-rc.N` version.

Required artifacts are Apple Silicon macOS (`.tar.gz` and `.dmg`), Linux `x86_64` `.tar.gz`, Windows `x86_64` `.zip` and updater `.tar.gz`, and `SHA256SUMS`. Intel macOS packaging is best effort. A manual `workflow_dispatch` defaults to `dry_run=true`: it produces CI artifacts with an ad-hoc macOS signature and creates no release. A non-dry run requires a version tag. To exercise RC artifact names without publishing, run a dry run on a branch whose package version is `X.Y.Z-rc.N`.

GitHub-hosted release jobs need repository secrets `APPLE_DEVELOPER_ID` (a **Developer ID Application** identity), `APPLE_CERTIFICATE_P12` (base64 certificate with private key), and `APPLE_CERTIFICATE_PASSWORD`, plus one complete notarization set: `APPLE_NOTARY_KEY` (the `.p8` contents), `APPLE_NOTARY_KEY_ID`, `APPLE_NOTARY_ISSUER`; or `APPLE_NOTARY_APPLE_ID`, `APPLE_NOTARY_PASSWORD`, `APPLE_NOTARY_TEAM_ID`. An Apple Development or Apple Distribution certificate is not a substitute. Credentials are required for both RC and stable publication; dry runs are the packaging check when they are absent.

The in-app updater looks up `trogdor-<version>-<os>-<arch>.tar.gz` on every platform, including Windows (`platform_asset_name` in `src/updater.rs`). `bundle-windows.py --archive` accepts that tar.gz name as well as the `.zip`. The updater does not select the `.zip`. Linux and Windows checksum lines use the same `SHA256SUMS` format as macOS.

When a release archive is not yet published for your version or platform, use the build-from-source commands above.


## Launch a particular account

In **Accounts**, select an account and click **Launch CLI** to open its native tool in a new terminal. Claude, Codex, Antigravity, Grok, and Gemini launches use that account's concrete profile. You can run several accounts for the same provider concurrently. These explicit launches are available in both Crew and standalone mode; they do not change routing policy, `active-defaults.json`, or existing sessions. They are manual native sessions, not managed routing reservations, and use the account you explicitly chose even when quota is unknown or stale. Automatic routing still requires fresh quota. No inference is submitted by the launcher.

**Launch desktop** opens an installed Claude, Codex, or Antigravity macOS application directly with a separate persistent desktop profile for the selected account. Claude and Antigravity desktop authentication is separate from CLI authentication: sign in to the intended account on first use. Trogdor does not copy browser tokens or change the normal desktop app's login. Codex receives the selected `CODEX_HOME`. Apps must already be installed in `/Applications` or `~/Applications`; other providers and platforms explain that isolated desktop launch is unavailable. Live desktop sign-in remains a separate platform check; fake-provider tests verify launch paths and environment isolation.

**Set as system default** is the provider-default feature. It changes what future ordinary `claude`, `codex`, `agy`, `grok`, or `gemini` commands use through the installed Trogdor shims. Existing processes remain pinned. Each provider has its own default. Shims must be first on the terminal's PATH; older terminal tabs need the reload command shown in **Settings → System shims** after installation. An explicit caller profile or shim bypass still takes precedence. Neither account launch button changes this default.

## System-wide CLI shims

Shims send new `agy`, `claude`, `codex`, `grok`, and `gemini` launches through the account saved in `active-defaults.json`. Already-running CLI processes stay pinned to the profile they started with. The hot path never opens SQLite and never writes Crew files or the OS keychain.

```sh
trogdor shims install --shell-rc
trogdor shims status
trogdor shims fix-path
trogdor shims use codex private:codex:personal --env-home /path/to/profile --label personal
trogdor shims clear codex
trogdor shims uninstall --shell-rc
```

`install` writes executable shims into `~/.trogdor/shims` on macOS and Linux. Windows rejects POSIX shim installation before writing files; native Windows provider launches remain available. `--shell-rc` appends an idempotent `PATH` block to the selected shell profiles (for example, `~/.zshrc` for zsh or `~/.bash_profile` for macOS bash). `status` reports whether each tool is shimmed, shadowed, or not installed, plus the active system default. `fix-path` moves that `PATH` block to the end of the shell profile so the shims win over earlier entries such as Homebrew. `use` sets one tool's default. The tool argument is `antigravity`, `claude`, `codex`, `grok`, or `gemini`, and `--env-home` is required. `clear` with no tool clears every default. `uninstall --shell-rc` removes the shims and the profile block. Add `--purge-defaults` to also delete `active-defaults.json`.

**Drain-then-Flip** applies a new default only after the tool has been idle. The state machine stays in memory: two consecutive idle ticks, then 10 seconds of hysteresis, then the saved default flips. A busy session is not moved underneath a running process.

**Already-open terminal tabs** keep the `PATH` they started with. Reload the shell before expecting shims to win. On macOS zsh that command is:

```sh
source ~/.zshrc
```

Settings → System shims copies the reload line for the shell it actually updated (`source ~/.bash_profile` for macOS bash, `source ~/.bashrc` elsewhere unless the shell is zsh).

One command can skip the saved default without uninstalling shims:

```sh
TROGDOR_BYPASS_SHIM=1 agy
```

An explicit profile variable (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `AGY_CONFIG_DIR`, `GROK_HOME`, `GEMINI_CLI_HOME`, `GEMINI_CONFIG_DIR`) also bypasses the shim for that invocation. Absolute paths such as `/opt/homebrew/bin/agy` never see a `PATH` shim.

Shim status checks files and the app's inherited `PATH` without executing shell profiles. Finder launches can inherit a different `PATH` from terminal tabs. When every shim is installed and the current Trogdor PATH block is last in each targeted shell profile, Settings shows **Shell configured**, even if the app still has an older PATH. It offers a reload command for existing terminals instead of repeatedly asking you to fix the same profile. **App PATH active** means the current process actually resolves the shims first. Missing scripts, edited blocks, symlinked profiles, or later profile commands still need attention. Run `trogdor shims status` in your terminal to verify its actual routing; JSON retains each tool's observed `path_state` even when the master status is `ShellConfigured`.

**Maestro Integration & Dual-Mode Seamless Session Rollover** points Maestro's provider binaries at the same shims and adds live fleet visibility (**Maestro** tab with **Agents**, **Provider Shims**, and **Switch History** sub-tabs, plus **Policies → Maestro**). New Maestro turns use Trogdor's per-agent route or system default while already-running turns stay pinned. When an account switches between turns in an open Maestro session, Trogdor automatically prevents session-resume failure warnings using two modes:

- **Native handshake (`MAESTRO_SESSION_ROLLOVER=1`):** When supported by the running Maestro instance, the shim emits a pre-exec `maestro_session_rollover` v1 JSON control frame, strips stale resume arguments, and injects smart-compacted handoff context before direct-exec.
- **Shim aliasing fallback (stock Maestro):** Uses a locked (`fs2`), mode-`0600`, symlink-safe, LRU-capped `<data_dir>/maestro-session-aliases.json` store plus an unbuffered line-by-line streaming JSON proxy (4 MiB line cap, signal forwarding, field-scoped session/conversation ID rewriting) so open tabs keep working seamlessly across A→B, chained B→C, and bounce-back B→A switches.

```sh
trogdor shims maestro status
trogdor shims maestro enable
trogdor shims maestro disable
trogdor shims maestro agents
trogdor shims maestro clear-route <AGENT_ID>
```

`enable` writes each provider `customPath` to `~/.trogdor/shims/<tool>`. `disable` removes those overrides. `status` probes the installed Maestro binary read-only (64 KiB stream chunks, zero subprocesses, never opening `app.asar`) and prints the detected `Rollover:` mode (`--json` includes `rollover_mode` and `rollover_label`). `agents [--json]` lists discovered Maestro agents and active per-agent routes; `clear-route <AGENT_ID>` removes an agent's pinned override. Shim commands do not require `--standalone`. Account and routing mutations still do when Crew is installed. See [Maestro Seamless Switching](docs/maestro-seamless-switching.md).

## Quota and usage intelligence

Quota reads use in-process HTTPS first, with at most four probes at once. Desktop Claude checks recover from locked credentials or HTTP 401/403 through a quiet native Claude control session in the exact account profile. At most two native checks run concurrently, with a ten-second deadline and process cleanup. Claude can refresh its own credentials; Trogdor sends no conversation prompt or inference request. Native readings are shown as last known and cannot authorize routing. Their original observation time is retained when the account's validated local cache matches the returned windows; otherwise age stays unknown. A newer validated local snapshot can replace older last-known values without a request. HTTP 429 retains its cooldown. See [Security](SECURITY.md).

| Provider | Read |
| --- | --- |
| Codex | `GET https://chatgpt.com/backend-api/wham/usage`, plus a read-only companion `GET .../rate-limit-reset-credits`. Banked reset credits are displayed and never redeemed. |
| Claude | `GET https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1` (plus cached `.claude.json` fallback). Extra usage and per-account `cedar_ember` reset credits are parsed read-only and never redeemed. |
| Antigravity | `POST https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary` (`User-Agent: antigravity/cli/1.5.25 Trogdor/<version> (quota monitor)`), including read-only `bankedResets`. A disabled `gemini-5h` bucket is kept only when the weekly Gemini window has at most 5% remaining (`0.0..=0.05`). Any other disabled or partial Gemini pair is rejected. |
| Grok | Grok 2.0+ Cursor-backed `POST https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage` (when an unexpired `cursor::session` is present) or legacy `GET https://cli-chat-proxy.grok.com/v1/billing?format=credits`, including embedded reset credits. |
| OpenRouter | Key spend, account credit, and the model catalog. No inference call. |
| Gemini, Copilot | Observation-only adapters. They never become managed routing providers on their own. |

Background session discovery only reads session metadata; workspace Git inspection waits until you open **Continue**.

Reset dates retain the provider's reported instant and display in your local timezone. Antigravity can return full-quota dates exactly one five-hour or weekly window after each check, so those dates move when checked again. Trogdor marks that pattern as an **estimate (≈)** while retaining the reported date and observation age; partial and exhausted windows keep their reported reset times. A newly started real window can briefly match this conservative estimate label. Missing dates and epoch placeholders remain unknown, and elapsed dates trigger rechecking rather than inventing refreshed quota. Codex API, native-response, and log reset fields share timestamp validation; merged duplicate windows use the later known reset so an earlier window cannot promise recovery prematurely.

Opening **Accounts** or **Providers** checks every supported account, including inactive profiles in both Crew and private Trogdor inventories. **Refresh quotas** repeats the full check regardless of standby age or account filters, while respecting provider rate-limit cooldowns. If a check is already running, requests combine into one follow-up refresh. Cached readings remain visible while checks run; failed reads retain their original age.

Claude checks run silently in an isolated profile first. For failed native recovery or a last-known native reading, **Open Claude** in **Limits & balance** opens that account's client; complete sign-in only if prompted, then check quota again. On macOS, **Allow Keychain access** remains an explicit recovery action for direct credential reads. Failed reads preserve prior values and their age. A native response with unknown observation age uses the provider retry cadence rather than waiting a full standby day.

Active accounts poll on the provider cadence: 45 seconds by default, 60 seconds for OpenRouter. **Standby account check-ins** keep idle connected accounts fresh: default **30 minutes**, configurable from **5 minutes to 24 hours** (`5m`, `15m`, `30m`, `1h`, `6h`, `24h` presets in **Settings → Refresh rates**). **Active-system-default polling** keeps the account named in `active-defaults.json` on the active cadence even when that account is otherwise idle, so the default you will launch next does not sit on the standby clock.

**Auth-file change detection & CLI re-auth banner:** Trogdor watches regular-file modification timestamps on provider credential files (ignoring symlinks) and triggers an immediate quota re-probe after you sign in. When an account requires CLI re-authentication (excluding transient HTTP 429 cooldowns and macOS Keychain ACL prompts), a compact **Re-auth (Launch CLI)** banner appears above the workspace with one-click CLI launch and automatic recovery verification.

**Smart limit-alert suppression** drops a depleted-account alert when the system default for that provider already points at a different account that is enabled, healthy, and under the routing threshold. The alert still fires if that default is missing, disabled, unhealthy, depleted, or the same profile. Unknown or stale quota never authorizes automatic routing.

**Settings → Refresh rates** saves a local-usage interval and a quota interval per provider. Local usage accepts 1–3,600 seconds (default 5). Native quota checks accept 15–86,400 seconds. OpenRouter API reads accept 60–86,400 seconds. OpenCode and Pi expose local usage only. Changes apply without a restart. A longer interval does not renew an old observation timestamp.

```sh
trogdor local-status
trogdor openrouter-status
trogdor crew-status
trogdor crew-status --watch
```

`local-status` is the direct native feed. `crew-status` reads Crew metadata without changing Crew. Optional Crew export diagnostics remain available. [Parity status](docs/crew-parity.md) describes deployment and provider limits.

## One-click Continue and handoff

**Continue** lists recent sessions and harvests a context preview: workspace, git branch & diff, project instructions (`AGENTS.md` / `CLAUDE.md`), saved plans & artifacts, checkpoints & touched files, and recent conversation turns—configurable under **Policies → Handoff defaults**. The preview shows size and the destination's remaining quota before anything launches. Demo stores can copy that preview. They cannot open a terminal.

**Hybrid Smart Summary and compaction** let you choose between **Smart summary** (explicit user-triggered AI brief paired with deterministic verbatim workspace state, never run in background polling) and **Full context** compaction fitted to the destination window. An OpenRouter model uses its reported context length. An Ollama model uses its reported context length, or 8,192 tokens when the model does not report one. Compaction is computed when the destination or model changes. It is not truncated silently on the managed-turn path described below. The portable managed-turn cap remains 256 KiB.

**Ollama local handoffs** launch the selected local model in a new terminal with the prepared prompt and the session's project folder. If Ollama is not running, or the chat has no project folder, Continue keeps the copy-context action and does not invent a launch.

**Isolated profile launching** starts the destination CLI with a canonical profile path only: `CODEX_HOME` for Codex, `CLAUDE_CONFIG_DIR` for a non-native Claude profile, `HOME` plus `AGY_CONFIG_DIR` for isolated Antigravity, and `HOME` for isolated Grok. On macOS, overridden `HOME` profiles bootstrap an isolated per-profile Keychain, and host `DOCKER_CONFIG`, `DOCKER_HOST` (`<= 103` bytes), `RUSTUP_HOME`, `CARGO_HOME`, and `GIT_CONFIG_GLOBAL` (rejecting symlinks) are inherited so Docker and local toolchains keep working. The source profile is not reused. Already-running sessions stay on the profile they started with. Checking the system-default option on that handoff is what later shim launches will read.

Managed multi-turn routing, explicit route approval, and reviewed recovery are available via `trogdor chat` and `trogdor context`, documented under [Keep context across account and provider changes](#keep-context-across-account-and-provider-changes), with past handoff and routing records visible in **Policies → History**.

## In-app updates

```sh
trogdor update check
trogdor update check --json
trogdor update check --channel rc --json
trogdor update install
trogdor update install --yes
trogdor update install --channel rc --yes
```

`update check` uses the saved channel (stable by default); `--channel stable|rc` overrides it for one command. Stable checks the latest published stable GitHub Release. RC examines up to 100 recent release records, choosing the highest semantic version among published stable releases and `X.Y.Z-rc.N` prereleases, including numeric ordering such as `rc.10` after `rc.9`. Alpha/beta releases, drafts, and inconsistent prerelease flags are excluded. Neither channel offers a downgrade; RC users can advance to the final stable version. The selected release must provide this platform's archive and checksums. It does not download the app. An empty public release feed reports **No published release** (`status: "no_published_release"` in JSON, exit 0). Connection failures, API rate limits, and malformed releases remain errors. `update install` downloads and verifies `SHA256SUMS`, then replaces a writable signed macOS `.app` only after `--yes` or a confirmation typed at a terminal. Neither command runs in a demonstration store.

**Settings → About** shows the running version. A live launch with automatic checks on (the default) runs one background check and never installs by itself. **Check for updates** repeats that check. **Check automatically on launch** saves the preference. **Include release candidates (RC)** opts into previews, saves the channel per data directory, clears the previous offer, and immediately checks the selected channel. Channel changes are disabled during installation and while waiting to relaunch. When a newer release exists, **Install & relaunch** replaces a writable macOS `.app` after the checksum and code-signature check. Otherwise **Download release** keeps the verified archive in the data directory and **Release notes** opens that release's GitHub page. `--demo` and `--capture` leave the saved preference alone and keep background checks off.

The replacement waits up to 30 seconds for the previous desktop process to release its store lock before opening its window. Ordinary duplicate launches still fail immediately. Source commits do not themselves become updates: increment `Cargo.toml`/`Cargo.lock`, tag the matching version, and let the release workflow publish the verified assets and checksums.

## Crew compatibility and live usage

The header always names the selected mode. In Crew mode it also distinguishes a running Crew process, stopped Crew, and unconfirmed runtime status. Process presence is not a router-health check. macOS and Linux use in-process OS metadata. Windows currently reports runtime unconfirmed. No process helper is launched.

Turning the switch off gives **Trogdor ownership of account selection and context handoffs for its managed conversations**. Turning it on observes Crew's existing setup. Trogdor applies its own thresholds and strategy to eligible private profiles before each turn, then carries the saved conversation to the selected account. The header distinguishes account setup needed, a stopped monitor, paused routing, waiting for capacity, and operational handoff ownership. **Connect accounts** opens setup/import when the managed pool is empty. Seeing a Crew account in monitoring does not make it a Trogdor routing account. Importing remains an explicit action.

**This controls Trogdor's integration, not a global Crew on/off setting.** It never shuts down Crew, changes shared aliases, or migrates running sessions. If selected Crew disappears, Trogdor stays in Crew mode and shows its availability. It never silently takes over. Mode changes wait for current actions and unsaved edits, and failed saves retain the previous mode.

The saved selection is per Trogdor data directory. `--standalone` and `--crew-dir` override it for a launch. An explicit UI switch saves the newly selected engine. Account and routing mutations still require `--standalone` on Crew systems, independent of the UI. `shims`, `update`, `discover`, `status`, `local-status`, `crew-status`, `openrouter-status`, `setup-status`, `uninstall`, `reset-system`, and a read-only `context` do not.

Crew detection checks its config/desktop ledgers and registry metadata before starting any private monitor. Trogdor reads private snapshots of both ledgers and the original Codex, Claude, Grok, Antigravity, and Gemini usage files. Known Crew shared-log links are resolved within approved roots. Accounts for all eight Crew harness types remain visible. OpenCode and Pi expose local usage only, because they have no native quota adapter. Copilot usage history stays ledger-only, matching Crew's collector. Its premium-interaction quota is still read in process.

**Usage** provides account/provider filters, high-resolution GPU charts across **6 timeframes** (`1h` at 15s, `24h` at 1m, `7d` at 15m, `30d` at 1h, `90d` at 6h, and `1y` at 1d), an **Actual vs Rolling avg** toggle, fullscreen flame mode with a 3D wind compass, prior-period comparisons, token composition, cache hit/savings, model totals, and clearly labeled API-equivalent estimates. **Accounts** puts Crew and private Trogdor accounts on one searchable grid with an inline **`+ Add account`** creation/sign-in panel (available in both Crew and standalone modes), fitting as many tiles as the window allows and paging only when needed. Tiles lead with dual 5-hour and weekly remaining quota headlines, reset timing, per-account reset credits, and `"Shared login"` badges when multiple Claude profiles share one `accountUuid`. Exhausted accounts show the last blocking reset, and older readings retain their remaining percentage and reset time with a **Last known** label. Local usage remains a separate secondary line. Local accounts expand directly to **Limits**, with large used/remaining gauges, reset timing, and provider reset credit cards (Claude `cedar_ember`, Codex reset credits, Antigravity `bankedResets`, and Grok embedded credits) plus Claude extra usage. Missing windows are labeled unavailable, and stale observations use muted gauges. Usage, Limits, Models, and Routing remain on the same page. OpenRouter keeps its balance/model picker first, with separate credit and API-key budget charts under Limits. **Resets** tracks personal reset countdowns, banked reset credits, advisory public reset feeds (`claude-resets.com`, `codex-reset.com`, plus reference links to `antigravityreset.com` and `costgoat.com/resets`), and opt-in expiring-quota harvest. **Maestro** shows discovered Maestro agents, provider shim wiring, per-agent routes, and switch history. Both inventories remain visible in either routing mode. **Policies** (**Rotation & chains**, **Maestro**, **Handoff defaults**, and **History**) observes Crew's existing decisions while Crew mode is on. Shared usage without confirmed ownership stays at provider level, counted once.

**Providers** starts with a **Total quota pool** across all visible local accounts, including accounts on other pages. The stacked chart separates confirmed remaining allowance, used allowance, and unknown quota; OpenRouter credit stays in dollars alongside it. Each account contributes at most one normalized allowance, using its tightest fresh quota window: two accounts with 50% remaining contribute `1.00 / 2`. Plans differ, so these are account allowances, not pooled tokens or transferable credits. Stale, missing, failed, future-dated, and invalid quota contributes no confirmed remaining allowance. Identical provider/profile roots count once; separate profiles are not assumed to share a billing account.

**Accounts** adds **Capacity by provider** above the tiles: Claude, Codex, Antigravity, and every other observed provider show their remaining allowances and current-report coverage. Select a provider in the chart to filter its accounts; select it again to return to all providers. This summary always covers the full visible inventory, independent of the account search and page. Removed accounts are excluded. Both views are read-only and do not change routing eligibility.

**Providers** groups the complete account inventory by provider in either routing mode. Select a provider to see burn, velocity, source coverage, and account allowance links. Crew/native and private Trogdor totals stay separate because imported histories can overlap. Provider colors follow Crew's brand-inspired palette, adjusted for readable contrast in Graphite, Paper, Midnight, Dre-Synth, and Pedurple. Quota tiles distinguish current, stale, and unavailable readings. Local budgets never appear as provider subscription allowance.

With Crew mode off, **Policies → History** shows Trogdor's own context transfers and account decisions. Each transfer records the source/destination account and provider, conversation, prior-turn count, context bytes, and outcome. **Review context** opens that conversation's saved workspace and history without discarding an unsent draft.

**OpenRouter** appears first in Accounts with its account credit balance on the tile. Click it to open **Balance & models**, which shows account credit, the API key budget, and a searchable dropdown containing the full available-model catalog. Select a model to see its ID, context size, and input/output pricing. Selection only changes the displayed details. A verified null key limit is labeled **No key cap**. Account credits remain a separate, shared balance. Public-catalog fallbacks are marked unconfirmed for the configured key. Trogdor reads the existing Crew/environment credential for current-key spend, account credit balance, limits, and a searchable model catalog with prices and context lengths. Metadata refreshes every minute by default. Live spend intervals appear after two successful observations. Historical model analytics requires OpenRouter management access. Otherwise only published Crew attempts can supply model history. The UI labels missing permissions, stale data, credential source, and the difference between available models and measured use. No inference requests or credential writes are made by this observer.

Local usage reads run every five seconds by default, off the UI thread. Cold scans index bounded history over successive refreshes. Partial coverage is labeled. Unchanged files are cached and new records are read incrementally. Trogdor reads native session logs for usage, minute/day charts, model activity, and cost analysis, and reads provider quota APIs inside the same process. Trogdor owns quota collection in both routing modes. Existing Crew publications remain an optional read-only source with their original timestamps. Desktop Claude checks may use the isolated native fallback after authentication failures. Other quota adapters and generic CLI probes remain in-process.

```sh
trogdor-desktop crew-status
trogdor-desktop crew-status --watch
trogdor-desktop openrouter-status
trogdor-desktop --standalone
```

## Music

**Settings → Music** controls playback, track, interactive timeline scrubbing/seek, and volume. Burnished Grove loops by default at 20% volume. Dragon of the Build Forge is the alternate theme. Both original MP3s are compiled into the executable and need no download, network connection, or external player. Music, theme, motion, celebration, fire stage, and menu-bar preferences persist locally. Preview captures are silent.

## Connect and route

The sections below describe explicit standalone routing. Build `trogdor` with `cargo build --locked --bin trogdor`, or substitute `trogdor-desktop` for the CLI. On Crew systems, include `--standalone` before these mutating commands. In PowerShell, executable paths can also be written with `/`. Append `.exe` if needed.

```sh
trogdor add codex personal
trogdor login personal
trogdor add codex work
trogdor login work
trogdor policy --threshold 90 --strategy fill-then-switch
trogdor policy --window weekly --threshold 85
trogdor start
trogdor status
trogdor run codex --dry-run
trogdor run codex -- exec "Explain this repository"
```

Ordinary native launches must go through `trogdor run`. Context-preserving handoffs use **Continue** in the desktop app, and managed multi-turn sessions use `trogdor chat`. An ordinary `codex` / `claude` command continues to use its existing profile unless a shim default says otherwise. Add a shell alias for `trogdor run codex --` if desired. The app does not rewrite native config directories. Shell profiles are only edited with Trogdor's marked blocks by Linux `./install.sh` (unless `--no-path`), Setup Wizard Step 1 (**Configure harnesses**), **Settings → System shims** (**Install shims** / **Fix PATH**), `trogdor shims install --shell-rc` / `trogdor shims fix-path`, and cleaned by `trogdor uninstall` / `uninstall.sh`.

Claude and Antigravity use native provider quotas. A local token budget is optional:

```sh
trogdor add claude research --daily-token-limit 500000
trogdor login research
trogdor run claude -- "Review this change"
```

| Adapter | Provider allowance | Local token monitoring | Automatic routing |
| --- | --- | --- | --- |
| Codex | Primary and secondary windows from the account usage API, plus banked reset credits | Session JSONL cumulative input/output deltas | Requires successful sign-in and a fresh quota response. Any configured local budget must also be measurable |
| Claude | OAuth usage API, including extra usage. Reported five-hour, weekly, and model windows | Session JSONL, deduplicated message usage including cache | Fresh native quota. Any optional local budget must also be measurable |
| Antigravity | Cloud Code daily quota summary (`antigravity/cli/1.5.25`), including `bankedResets`. Five-hour and weekly model-group limits. A disabled five-hour bucket counts only when weekly remaining is at most 5% (`0.0..=0.05`) | Native brain usage records | Fresh native quota across reported model groups. Managed turns use ACP |

`add` accepts `codex`, `claude`, or `antigravity`. Grok, Gemini, and Copilot are monitored. They are not managed routing providers.

Local usage covers these managed profiles on this machine. It does not measure another computer or a separately used native profile. A local budget is not the provider's subscription allowance. Quota reads make no inference requests or credential migrations. Desktop Claude recovery lets its native client refresh its own credentials in the selected profile. If recovery fails, quota remains unavailable or last known. Native results without observation age cannot authorize automatic routing.

## Explicit standalone import

Use **Setup / import** or inspect discovery keys with:

```sh
trogdor discover
trogdor import DISCOVERY_KEY
trogdor import DISCOVERY_KEY --name personal --daily-token-limit 500000
trogdor budget personal 600000
```

Discovery checks Crew's CLI registry (`CREW_CONFIG_DIR`, otherwise the config root's `crew/ledger.db`), its desktop registry, and native/managed Codex, Claude, and Antigravity directories. `--crew-dir PATH` selects an additional explicit CLI registry path. Other detected harnesses are labeled unsupported. Imports are idempotent by canonical source profile, preserve disabled state and cached quota, and retain Crew's active preference and initial routing strategy. Cached quota cannot authorize automatic routing. Existing Trogdor policy is not overwritten by later imports.

Imported Claude accounts need valid credentials in their private profile and a successful quota check. Keychain-only authentication is not copied; sign in to the new profile in that case. A local daily budget is optional. Import retains a conservative 24-hour usage baseline. If the old history cannot be read completely, local-budget routing remains unavailable until that baseline expires. Crew and the original profiles are unchanged. Native session archives, executable settings, and exact in-memory round-robin positions are not imported.

## Keep context across account and provider changes

For one-click interactive handoffs from recent native sessions, open **Continue**, choose the session and destination account or fallback model, and review the harvested context preview before launching. For managed multi-turn conversations via CLI, use `trogdor chat` with a project directory separate from Trogdor's storage. Within-provider rotation carries the same durable history. Enable both providers and the relevant client/source destinations in **Policies** (or via `trogdor policy` / `trogdor client-policy`) to allow fallback. Existing conversations retain their own provider approvals until explicitly updated.

```sh
trogdor policy --providers codex,claude
trogdor chat work --workspace /path/to/project --prompt-file request.txt
trogdor context work
trogdor context work --allow-providers codex,claude
```

Write the request into `request.txt` before `chat`. An explicit `chat --provider claude` starts with Claude if global policy, the client/source rule, and that conversation permit it. Fallback uses their intersection. Every cross-provider transfer requires explicit review, including first-turn fallback. The CLI prints a plan and exits 75 without starting provider work when review is required. Inspect `route PROVIDER --session NAME --client CLIENT`, then repeat `chat` with `--approve-route 'EXACT_APPROVAL_VALUE'` from that plan. Outdated approvals are rejected. Neither a preview nor an approval reserves capacity. The portable checkpoint contains requests, responses, account/provider provenance, and reported tool activity in order. It is passed through stdin to a fresh target session. Historical material is identified as data, not system instructions. This does not transfer hidden model state, arbitrary native sessions, attachments, or permissions. The same workspace files remain available. Native tool permission checks still apply.

Trogdor saves the pending checkpoint and handoff receipt in one SQLite transaction before launching a different account. It marks context delivered only after the stdin write finishes, and marks the turn completed only with a durable completed checkpoint. Interrupted transfers require review. Reviewed recovery is recorded separately. The timeline retains 1,000 receipts and displays the latest 30. Full receipts remain in their conversation checkpoints. Initial selection and same-account continuation are not labeled as account handoffs. A stopped process with a pending receipt is unconfirmed until its context is reviewed, never proof of completion.

If a turn fails, times out (15 minutes), or is interrupted, its pending checkpoint blocks replay. Review **saved context** and the workspace, enter a recovery summary, and choose **Record reviewed recovery**. The CLI equivalent is:

```sh
trogdor context work --recover-from reviewed-summary.txt
```

Portable context is capped at 256 KiB, individual input at 64 KiB, and persisted records at 2 MiB with recovery headroom. Exceeding a limit stops visibly. History is never silently truncated. Copy/export and summarize into a new conversation when needed. Closing the desktop during a managed turn can interrupt that turn. The desktop-owned monitor stops. An explicitly started CLI monitor is independent. Ordinary `trogdor run` keeps native terminal behavior and **does not transfer conversation context**.

## Policies and routing controls

- **Policies → Rotation & chains** consolidates per-provider account rotation rules (strategy, threshold, and active signals) alongside multi-provider failover chains across Trogdor, Maestro, Native CLI, and Native desktop clients. Empty destinations block that source/client. Exclusions apply to explicit account launches too. Managed adapters support Claude, Codex, and Antigravity. Other provider types remain visible in monitoring.
- **Policies → Maestro** configures Maestro auto-switch rules, between-turns failover behavior, and per-agent route policy defaults.
- **Policies → Handoff defaults** configures **Smart summary** vs. **Full context**, summarizer selection (Hybrid Smart Summary), workspace memory layers (Git branch & diff, Project rules `AGENTS`/`CLAUDE`, Saved plans & artifacts, Checkpoints & touched files), recent turn limits (`12`/`24`/`48`/`64`), delivery mode (**Open in Terminal** vs. **Copy for Desktop**), optional system-default update on launch, and Ollama / OpenRouter fallbacks.
- **Policies → History** lists recorded handoff transfers, Crew session transitions, and account routing decisions without replaying work.
- Native CLI/desktop and Maestro rules default to the same provider. Enable cross-provider destinations explicitly. Cross-provider context still requires exact review. The optional **Review same-provider account changes** rule also applies to managed turns. Ordinary `run` launches one pinned native session and does not migrate it.
- Maestro integrations must invoke Trogdor with `--client maestro` (or use Maestro Shim Integration). Existing agents are not intercepted. For an external native session, harvest it in **Continue** or copy its context into `trogdor chat`, then review the destination before sending. No messages are injected into another application's private session.
- The default threshold is 90% used. Every reported window must be below its effective threshold. `--window` overrides the global threshold for that window (`five-hour`, `weekly`, or `local-daily`). It is not cleared by changing the global value.
- Strategies: `fill-then-switch`, `least-used`, `round-robin`. Manual `switch ACCOUNT` takes priority for the next eligible launch, then the configured strategy resumes.
- Observations expire after 180 seconds by default (`policy --stale-after SECONDS`). A reset timestamp triggers rechecking. It never fabricates a new allowance.
- Unknown or stale accounts do not auto-route. `run PROVIDER --account NAME -- ...` explicitly permits an unverified account, but still rejects known exceeded limits and disabled accounts.
- `run --dry-run` changes no selection, history, or reservation. No available account exits 75. `run --wait` waits for capacity and preserves a clean stdout for the CLI's own output.
- `enable ACCOUNT --enabled false` pauses an account. `policy --paused true` pauses automatic routing.
- `start` starts a separate monitor. `stop` stops it without stopping CLI sessions. `monitor` runs in the foreground. `monitor --once` refreshes once. `refresh` also performs a one-shot observation.

```sh
trogdor client-policy native-cli claude --destinations claude --confirm true
trogdor client-policy maestro claude --destinations claude,codex,antigravity
trogdor client-policy native-desktop codex --block
trogdor policy --exclude antigravity
trogdor route claude --client maestro --next
```

On macOS, click the **Trogdor dragon** in the menu bar for a 4-view status panel (**Token burn**, **Resets**, **Maestro**, and **Accounts**), with Linux and Windows tray modules sharing the same 4 switchable screens. Choose the default starting screen via **Settings → Appearance & fire → Default menu-bar/system-bar display**. The panel uses the same Burninator Ink artwork as the console and Dock, with the active theme's flame palette. Provider-colored cards show token/spend history, quota or balance gauges, active-account status, and source ownership. Missing and stale readings are labeled. They never look like fresh capacity. **Open account details** goes directly to that account's full view. Scroll through eight accounts per page, then use Previous/Next for the rest.

The panel updates while open, preserving scroll position and keyboard focus when the selected account remains on the page. The routing owner and provisional next accounts are visible above the cards. Detailed client previews and transfer alerts follow them. In Crew mode, Crew selects the next account. Previews expire after 15 seconds and never start work. Refresh, Accounts, Policies, Continue, and Settings are available directly. Escape, another click on the icon, or an outside click closes the panel. Disable it in **Settings → Appearance & fire**. The panel and icon live in Trogdor's desktop process and close with the app.

Monitoring checks native quota about every 45 seconds by default for active accounts and for the active system default, with at most four probes in parallel. Idle accounts use the standby cadence. Local usage scans default to five seconds. Both the active intervals are configurable independently per provider in Settings → Refresh rates. Limits govern routing decisions, not hard termination or guaranteed spend caps: in-flight work can continue past a threshold. Up to 20 accounts and 20 fresh session reservations are supported. After a machine sleeps, session accounting recovers without killing healthy processes. The count can temporarily omit a process whose reservation could not be restored.

## Desktop workflow and themes

The desktop opens at **1100 × 720** and supports **980 × 640**. Eight top-level tabs—**Usage**, **Accounts**, **Providers**, **Resets**, **Maestro**, **Continue**, **Policies**, and **Settings**—share fixed navigation and status controls across Crew and standalone modes. **Providers** summarizes pool capacity across providers/accounts; **Accounts** includes capacity by provider, inline **`+ Add account`**, plus per-account **Launch CLI** and macOS **Launch desktop** controls; **Resets** tracks reset countdowns, banked credits, and advisory public feeds; **Maestro** inspects live Maestro agents, shims, and switch history. Unknown and stale coverage stays distinct from usable capacity. The Accounts grid adjusts rows and columns to its available space and hides pagination when all tiles fit. Discovery results and activity are paginated; longer detail content scrolls inside bounded panes. Select an account row to inspect allowances, copy sign-in, set its budget, pause it, or choose it for the next turn. Account search covers names, providers, and statuses.

On first live launch in **Trogdor standalone mode**, Trogdor automatically opens the **4-step Setup Wizard** (**`1 Harnesses`** — Harnesses & CLI PATH, **`2 Discover`** — Find your accounts / Choose accounts to import, **`3 Accounts`** — Connect accounts, **`4 Routing`** — Choose your routing), persisted in `setup-state.json` and skipped in `--demo`/`--capture` stores. When Crew is auto-detected on first launch, **Crew mode** starts **ON**; switch **Crew mode OFF** to run or re-run the wizard via **Setup / import** in the header or **Settings → About → Re-run setup wizard**. Footer controls stay explicit at each step: **`Skip setup`** on first-run auto-launch (**`Close setup`** when opened manually), **`Continue without shims`** on Step 1 before applying harnesses, **`Import N & continue`** on Step 2 with selections, **`Back`**, and **`Save & start monitoring`** on Step 4. Setup cannot be dismissed while an import/create operation is running. Switching views preserves unsaved handoff and policy edits cleanly.

Choose **Graphite**, **Paper**, **Midnight**, **Dre-Synth**, or **Pedurple** in the header. Theme and animation preferences persist in the selected account store, independently of routing policy. `--theme graphite|paper|midnight|dre-synth|pedurple` is a one-launch override (`pedurple` also accepts the `purdurple` alias). Changing the picker saves the new choice. Existing account stores without appearance settings start with Graphite.

## Rendering

The dashboard uses Iced 0.14 and wgpu. Fire is a custom 2D GPU Navier-Stokes hearth fluid and Planckian blackbody WGSL shader driven by observed token velocity, colored by the active theme, with realistic slow-rolling flame physics, interactive click-hold/drag blowing, a **fullscreen Usage flame mode** with a 3D spherical wind compass, streak-tiered hearth intensity (`7d Embers`, `30d Golden Core`, `100d Dragon Breath` twin plumes), and burn-chart thermal convection shimmer. **Settings → Appearance & fire** configures four increasing thresholds for embers, flames, blaze, and full fire (25%, 50%, 75%, and 100% intensity; defaults 6,250, 12,500, 18,750, and 25,000 observed tokens/minute), **Milestone animations** (`Full` / `Subtle` / `Off`), **Celebrate 1M+ tok/min burnination**, **Dragon Breath hearth (twin plumes)**, and an interactive **Milestone animation previews** gallery covering all 10 GPU Trogdor celebrations (including **Olympic PR Lift · Personal Best** with 3 white judges' lights, **Thatched-Roof Token Cottages**, **Dragon Inferno**, **Dragon Reborn**, **Dragon Torch Relay**, **Castle Signal Braziers**, **Dragon's Token Hoard**, **Dragon's Hearth Reign**, **Burninator's Hearth Draft**, and **Forge Bellows Reignited**), all wired to the active theme's fire palette. Turning off **Animate token burn** disables continuous window animation and falls back to static reduced-motion celebration cards. Window animation pauses when unfocused. Every desktop tooltip routes through `appearance::tip` / `appearance::tip_styled` / `appearance::hint` with opaque elevated surfaces and `>= 7.0:1` WCAG AAA contrast across all 5 themes.

The selected identity is **Burninator Ink (option 2)**. Its transparent dragon mark appears beside the theme-colored title, and its icon shows a discrete burn heat level in that theme's flame palette. The original opaque wordmark assets remain available for other uses. Original artwork is in `assets/brand/options/02-burninator-ink/`. OS icons update only when their heat level changes, checked every five seconds: AppKit updates the macOS Dock icon. Iced updates the Windows/X11 window icon. Wayland launcher icons and desktop-specific docks may remain static. Those shell integrations need validation on each target desktop. They are not a portable GPU canvas.

For an isolated sample with no provider activity:

```sh
trogdor-desktop --data-dir .local/demo --demo
trogdor-desktop --data-dir .local/capture-demo --demo --capture .local/preview.png --theme paper --capture-width 980 --capture-height 640
```

Capture renders an actual hidden Iced/wgpu window, audits the native layout for off-window controls and collapsed pagination, saves PNG, and exits. Capture-only view selectors are available for developer verification. They do not simulate mouse/keyboard interaction. Demo stores are permanently marked and cannot launch providers, log in, or start monitoring. Use another directory for real accounts. Reusing a demo preserves its cached values, including their age. Use a new demo directory for fresh sample data.

## Storage and verification

Default storage uses the OS per-user application-data directory. `--data-dir PATH` on either binary selects another store. The layout is `state.sqlite3`, `monitor.lock`, `monitor.log`, and `profiles/ACCOUNT/`. On explicit import, Trogdor reads and copies only selected Codex `auth.json`, Claude `.credentials.json`, or Antigravity file-token credentials into private profiles. Discovery reads metadata only. Snapshots and receipts never contain credential contents. Native config, hooks, plugins, and shell templates are not imported. Conversation checkpoints contain private user text and reported tool activity in SQLite. Copy/export them only when intended. Directories use private Unix permissions. Windows relies on the per-user directory ACL. Symlinks and reparse points are refused in storage paths, so use a physical local directory.

```sh
cargo fmt --check
cargo test --locked --all-targets --features desktop
cargo clippy --locked --all-targets --features desktop -- -D warnings
```

Tests exercise SQLite concurrency, stale/unknown windows, failed-refresh retention, no-op previews, lease recovery, hostile paths, log parsers, detached monitor lifecycle, and fake CLI argument/exit behavior. See [architecture](docs/architecture.md) and [Crew parity](docs/crew-parity.md).

[Changelog](CHANGELOG.md) documents releases through `v0.1.16` and is attached as the GitHub Release body by `.github/workflows/release.yml`. [Security](SECURITY.md) describes the read-only quota model, private files, and how to report a vulnerability in private.

Local validation is on macOS. Linux, macOS, and Windows checks are [`.github/workflows/ci.yml`](.github/workflows/ci.yml). A green remote run is still outstanding. Remaining-provider login/quota smoke tests, signed installers, launch-at-login registration, migration of existing opaque native sessions, additional provider adapters, and Windows/Linux tray runtime checks remain follow-up work. Native tray/status views and reviewed managed-turn handoffs are implemented. Live provider continuity still needs validation.

## Removing accounts and Antigravity handoffs

Expand an account on **Accounts**, choose **Remove**, then **Remove from Trogdor**. Private profiles leave the routing pool immediately. Observed native/Crew accounts are hidden locally. No provider credential or Crew configuration is deleted. Running processes retain their profile, and saved conversations remain intact. **Removed** lists restoration actions. Restored private accounts stay disabled until explicitly enabled. CLI equivalents are `remove ACCOUNT` and `restore private:PROVIDER:ACCOUNT` (use `--standalone` with Crew installed). `restore` also accepts `crew:provider:id` and `openrouter`.

Antigravity is available in setup and **Policies**. Approve it in the routing policy and each existing conversation before sharing context. Its native ACP adapter receives complete prior requests, responses, and reported tool activity at turn boundaries. It uses an isolated HOME and file-token storage. Interrupted work requires review. Arbitrary native/Crew sessions are not taken over. No Crew install or running process is required for these paths.
