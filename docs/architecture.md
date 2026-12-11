# Embedded desktop monitoring and explicit routing

```mermaid
flowchart LR
  native[Native CLI allowances and local logs] --> monitor[In-process observer / private monitor]
  monitor --> db[(SQLite: accounts, observations, policy)]
  ui[Iced dashboard] <--> db
  launch[trogdor run] --> select[Transactional selection and reservation]
  db <--> select
  select --> child[Native CLI with a concrete profile path]
  db --> fire[Token rate → shader and OS icon]
```

One Rust package deliberately keeps the first version small. The library contains model, profiles, store, provider and service modules. The CLI and desktop share that library. The packaged desktop also executes CLI subcommands, so there is no companion executable requirement. Its default observer reads Crew; standalone mode starts an in-process monitor thread with the existing lock and heartbeat. Closing the desktop joins that thread. Explicit CLI `start` remains the opt-in independent service. SQLite WAL is the private control plane; no TCP listener is introduced.

## Relationship to Crew

When Crew is detected, the initial default is read-only Crew compatibility; a saved desktop engine choice takes precedence. Both registries are merged by harness/profile with the newest duplicate metadata retained. Native/shared logs are scanned without copying credentials; ambiguous ownership remains provider-level. The previous independent implementation analysis below applies only to explicit standalone routing. See [current parity status](crew-parity.md).

Analysis used the sibling Crew checkout at commit `8c00659`, principally `crates/crew-core/src/harness/registry.rs` and the orchestration layer. Crew couples account pool management, telemetry, profile provisioning, shell aliases, and some stop/resume behavior to a much broader agent system. Trogdor implements the narrower account-management path independently; it does not import personas, prompts, agent orchestration, native-profile repointing, or broad credential migrations. The explicit account importer now reads CLI/desktop account registries and copies selected auth files into isolated profiles.

The reviewed Crew code used a fixed 95% selection threshold and a summary that could prioritize the primary allowance. Trogdor evaluates every reported window against configurable global/window thresholds. A process receives its concrete profile directory at spawn time, so selecting a different account never changes credentials underneath a running process.

The reviewed Crew implementation includes Unix-specific profile/shell and PTY paths. This version avoids those dependencies in the core. Windows executes native `.exe` files directly rather than attempting to reinterpret npm command scripts.

## Invariants and tradeoffs

- Account names are validated path components. Profile environment overrides and inherited provider API credentials are scrubbed before native invocation. Discovery never reads credential contents. Explicit import copies only allowlisted native auth files; no executable configuration is migrated.
- A successful native login marks the profile as authenticated. It does not assert an eternally valid credential; provider probe failures still block Codex automatic routing.
- All known windows bind, including local budgets. Incomplete observations retain last-known windows and cannot auto-route. A later fresh complete response replaces the retained state.
- UTC observation time, provider reset time, and policy freshness determine eligibility. Out-of-order observations cannot overwrite newer ones.
- IMMEDIATE SQLite transactions serialize decisions. Dry runs roll back. A one-shot manual next choice precedes the strategy but still needs fresh available capacity.
- Heartbeats reserve ordinary concurrent launches. Existing child processes survive bookkeeping failures. Expired lease recovery is best-effort, not a hard process-count/security boundary after sleep or wrapper death.
- Local scans cap directory depth, entries, bytes, and record size; reject final symlinks/FIFOs; deduplicate Claude messages. Incomplete scans cannot authorize local-budget routing. This is not a sandbox against a hostile process running as the same OS user, including ancestor-directory swap races.
- Budgets are soft routing thresholds. The monitor neither estimates the cost of a future command nor aborts a running command at a threshold.
- Native provider output is untrusted parser input. Provider errors are summarized without exposing raw protocol or credential payloads.

No repository docs/code convention conflict existed in the initial empty repository. Differences from Crew are intentional product decisions, not promises that every Crew adapter was ported.

## Import and managed context boundaries

`discovery -> bounded metadata -> user selection -> private staging -> SQLite import`
uses canonical provider/profile identity for deduplication. Credential staging and
bounded usage scans run before the writer transaction. Source alias targets must
be expected provider directories inside the home directory. Crew ledger sidecars,
auth symlinks, malformed credentials and destination collisions fail closed. A
promoted directory carries an ownership receipt so a retry can recover an interrupted
DB commit; failed unpromoted staging is removed. Native settings are never executed.

`conversation -> approved providers -> transactional account reservation -> pending
checkpoint -> native JSON stream -> durable completed turn` is separate from the
opaque interactive `run` path. Per-conversation file locks prevent simultaneous
turns and recovery. Global policy cannot silently broaden an existing conversation's
provider approvals. An explicit provider is tried first; only approved fallback
providers can receive history. Workspace and credential store cannot overlap.

Context is portable historical data, including reported tool calls/results, rather
than a native session-file rewrite. Checkpoints precede execution and follow retained
activity. Storage limits leave room for a reviewed recovery summary. Oversized stored
rows are errors, never missing conversations. Checkpoint writes use a blocking worker;
lease-heartbeat failure does not kill an active harness. Completed state must be saved
before another turn starts. Codex project trust is forced untrusted for the managed
path; Claude does not load user/project settings or configured MCP servers there.

Native protocol references: [Codex exec event schema](https://github.com/openai/codex/blob/main/sdk/typescript/src/events.ts),
[Claude programmatic CLI](https://code.claude.com/docs/en/headless), and
[Codex project trust configuration](https://learn.chatgpt.com/docs/config-file/config-reference).
Installed `codex exec --help` and `claude --help` were also inspected. Process fixtures
exercise these interfaces without claiming live-model continuity or identical native
permission behavior across harnesses.

## Desktop layout and appearance

`src/desktop/views.rs` renders one bounded workspace below fixed navigation.
The Accounts grid measures its actual Iced content bounds, fits 300-pixel minimum
width / 158-pixel height tiles with 12-pixel gaps, and only reserves pager space
when all accounts cannot fit. Resizing recomputes columns and rows. Discovery and
activity retain bounded pagination; there is no whole-window scroll. `setup.rs` owns its four-step state (`1 Harnesses`, `2 Discover`, `3 Accounts`, `4 Routing`) and fixed
footer. A busy setup cannot be replaced by navigation, re-opening setup or Escape.
The conversation composer retains its draft when views change; its history uses
one turn per page with a bounded reading area.

`appearance.rs` supplies semantic colors for Graphite, Paper, Midnight, Dre-Synth, and Pedurple. Each theme carries its own flame palette, shared across `flame.rs` / `flame.wgsl` (hearth fluid + fullscreen 3D wind compass + streak tiers `7d`/`30d`/`100d` Dragon Breath), `burnination.rs` / `burnination.wgsl`, `celebrations.rs` (10 GPU Trogdor milestone celebrations with `Full`/`Subtle`/`Off` levels and Settings previews), `charts.rs` / `charts.wgsl` (high-res 6-timeframe GPU charts + thermal convection shimmer), and `icon.rs` (Dock/tray heat + 1.5s ember pulse). Every desktop tooltip routes through `appearance::tip` / `appearance::tip_styled` / `appearance::hint` (100% opaque surface, border, shadow, viewport snapping, `>= 7.0:1` WCAG AAA contrast across all 5 themes).
`DesktopPreferences` is separate from routing policy and persists atomically in
the existing metadata table. Unknown/oversized serialized preferences fail
validation; the desktop reports the failure and uses Graphite until the user
saves a valid choice. UI saving runs on a blocking worker, with one pending
appearance write per window. Multiple windows sharing a store use last-writer
appearance semantics; preferences contain no account secrets.
`auto_check_updates` is a strict JSON boolean on those preferences. A missing
key loads as true. `--demo` and `--capture` do not rewrite the saved flag;
`DesktopPreferences::background_update_check` stays off for those launches.
`trogdor update` is an explicit check or install. It refuses a demonstration
store through `Store::require_live`. Install without a terminal requires
`--yes`, and that refusal happens before any release download.

`layout.rs` traverses the actual Iced widget tree during hidden captures. It
checks named shell regions, widget containers and focusable controls against
the viewport, checks pagination height, and excludes intentional long-text
contents inside the bounded transcript scroller. Geometry checks supplement
visual inspection; they are not mouse/keyboard or accessibility certification.


## Routing engine selection

`metadata.routing-mode` is separate from appearance/audio preferences so delayed
preference saves cannot undo engine ownership. A missing record preserves automatic
first-launch detection. An explicit saved Crew selection stays selected even when
Crew is unavailable. Launch flags override the selection for that launch.

The desktop serializes mode changes, blocks mutations during the transition, and
joins the old embedded monitor on a worker before acquiring a new monitor owner.
A failed durable save restores the original selection and monitor where possible;
restore failure is shown explicitly. Observation messages carry a mode generation,
so late reads from the previous mode cannot populate the current UI. The source
scanner and selected accounts are reset after a transition. Crew-owned files and
running sessions are never modified. Crew's inspected CLI/IPC does not provide a
global routing-enabled switch; the UI deliberately describes integration ownership.

Crew presence is inspected through bounded OS process metadata, without launching
`ps`, `tasklist` or a discovered Crew executable. Runtime presence is a display hint,
not quota freshness, routing authority or proof of account eligibility.

## Crew telemetry publication

Updated Crew publishes its zero-secret account DTO into `account_telemetry_cache`
in the existing ledger. Trogdor reads private DB/WAL copies and maps the same
usage, vendor windows, original timestamps and analysis into account/provider
views. Complete provider coverage uses exported account totals; partial coverage
keeps local-log provider totals. Sources are never added twice. The fixed five-hour
analysis fields avoid conflating model usage with a provider's quota window.
The desktop collects local usage and reads provider quota APIs itself. Existing
Crew publications also remain visible as optional independent observations; failed
direct reads do not erase them or renew their timestamps.
Crew compatibility selects routing ownership only. `quota::Collector` bounds direct
HTTPS reads to four, pins concrete profile paths, caches for each provider’s configured
interval (45 seconds by default), and preserves
original limit ages after failure. Read-only credential access uses bounded profile
files and quiet in-process OS credential reads. Fixed HTTPS endpoints reject
redirects/proxies/retries and bound responses to 256 KiB with six-second deadlines.
Desktop checks enable a Claude-only fallback after keychain lock or HTTP 401/403.
It runs native `initialize` / `get_usage` control messages with no conversation
prompt, in an empty private directory and a minimal environment pinned to the
selected account. At most two native clients share the four-probe limit; timeout
and cancellation kill their Unix process groups. HTTP 429 never triggers fallback.
See `crew-parity.md` for current behavior.

`removed_accounts` stores local tombstones. Removing a managed account atomically
disables it, clears active selection and excludes it from future selection; profile
files, leases and conversation records remain. Restoration never auto-enables it.
Antigravity uses ACP in the existing durable conversation pipeline. The client
advertises no filesystem/terminal capabilities, cancels unexpected permission
requests, bounds all frames/context and checkpoints partial response/tool activity.
A failed turn remains pending for explicit review; it is never retried automatically.

## Client policies, route review and native status menu

`Policy` intersects global provider inclusion with a directed destination list per
client/source provider. Trogdor inherits the existing provider order; Maestro and
native clients default to same-provider only. An explicit empty list blocks routing.
The shared `routing` module evaluates installed adapters, fresh capacity and saved
conversation approvals. All cross-provider transfers require review; same-provider
account changes can require it too. Previews do not mutate selection or reserve work.

Execution locks the conversation and rechecks the exact source, turn count and target
approval. The reservation transaction then checks the policy version by value and
the chosen account again. Global exclusions also apply to managed `run --account` launches and
background reconciliation. The Accounts native launch buttons are manual provider
invocations, like a pinned shim, and do not reserve or automatically route work. Existing process profile paths and failed-turn recovery
remain unchanged. `run --client` identifies a launcher; `chat --client` identifies a
managed context flow. This is an integration contract, not automatic interception
of external Maestro/native sessions.

The macOS status surface uses a retained AppKit status item, transient `NSPopover`,
view controller and action target, all on the main thread, while Linux (`tray_linux.rs`)
and Windows (`tray_windows.rs`, `status_window.rs`) share the same 4-screen projection
(`TokenBurn`, `Resets`, `Maestro`, `Accounts`, with a persisted `StatusBarView` default in
**Settings → Appearance & fire**). It decodes the existing
transparent Burninator Ink mark for a full-color menu-bar icon. A bounded projection
reuses account identity, quota-window selection, cloud spend and provider/theme
colors. Native text controls and Quartz paths render eight account cards per page;
unknown capacity is dashed and stale values remain explicitly last known.

Callbacks queue navigation by stable account key or the existing manual-refresh
message. They never query providers or mutate routing. A worker computes advisory
routes from the same evaluator; previews expire after 15 seconds, including on a
backwards clock. Open content rebuilds only when its projection changes, retaining
scroll position and account-key keyboard focus. Closed popovers rebuild on the next
click. The screen containing the status button determines the available height.
Escape/outside clicks dismiss the popover; disabling the preference releases it
and its status item. Painting state tolerates main-thread TLS shutdown order.
No daemon, second app or Dock icon is added. Crew mode never predicts Crew’s target.

Fire preferences are separate from routing policy: four validated, increasing
token/minute thresholds map continuously to shader and Dock intensity. Old saved
preferences receive the previous 25,000-token/minute full-fire default.


## Per-provider refresh scheduling

`refresh::Settings` is validated inside persisted desktop preferences. Missing
entries keep defaults: local scans 5 seconds, native quota 45 seconds, OpenRouter
API 60 seconds, and standby account check-ins 30 minutes (`1_800` seconds, configurable
from 5 minutes to 24 hours via `5m`/`15m`/`30m`/`1h`/`6h`/`24h` presets). Regular-file
mtime watching on provider auth files (`quota::auth_file_modified_after`, rejecting
symlinks) triggers immediate re-probes after CLI sign-in, paired with a compact
**Re-auth (Launch CLI)** banner in `src/desktop/handoff.rs`. `src/resets.rs` and
`src/desktop/resets.rs` provide the **Resets** tab, tracking personal countdowns,
banked reset credits, advisory public feeds (`claude-resets.com`, `codex-reset.com`,
bounded to 512 KiB, 30-minute cadence), and opt-in expiring-quota harvest. The usage
scanner (`src/usage.rs`) bounds scans to `12,288` total files (`4,096` per provider,
`50,000` directory entries per source), tracks last attempts and cached file inventories
per harness, reading only due providers while retaining other parsed samples.
New/removed sources force inventory reconciliation. Cached metrics keep the last
actual provider-scan timestamp; one stale provider cannot suppress another
provider’s fresh burn visualization.

Desktop usage, native quota and OpenRouter jobs run separately. Late quota results
merge only quota fields into matching account keys and concrete roots; they cannot
replace newer usage or populate a replacement profile. The native collector keeps
per-account cache deadlines using the provider interval. Managed monitoring uses
per-provider in-flight state and file locks shared with manual refresh; at most
four native adapter probes run concurrently. Failed attempts are scheduled normally,
not retried in a tight loop. OpenRouter has one in-flight API job, and optional local
Crew activity has its own usage interval.

Saving an interval changes the next due check, without resetting other providers.
Manual refresh bypasses due timers but respects in-flight guards. These cadences
never change the source timestamp or the routing freshness deadline, and never
write Crew settings. Unsupported native quota adapters remain explicit in Settings.

## Direct quota endpoints (`src/quota/`)

`parse_timestamp_ms` validates RFC3339 offsets and epoch seconds/milliseconds;
Codex direct, native-response and log reset paths use the same bounded parser.
Zero/epoch placeholders never become displayed reset dates. When native Codex
windows with the same duration are merged, the reset is the latest known date;
one missing date keeps the combined reset unknown.

Antigravity can report unused windows as request time plus five hours/seven days.
`quota::reset_is_estimate` recognizes exactly zero usage and that date shape within
ten seconds of the original observation time. It annotates the account summary
and detail display without changing raw dates, quota, persistence or routing
freshness. The tolerance covers the six-second request deadline and timestamp
precision; a just-started real window may conservatively receive the same label.
Classification uses the saved observation time, never the current UI clock, so
restarts and stale cached observations retain their meaning. Other providers and
partial/exhausted Antigravity windows are not classified by this rule.

Monitoring probes are in-process HTTPS to fixed hosts. Redirects, proxies, and
transport retries are off. Responses are bounded. The reader does not refresh
tokens or send inference. Generic CLI/library probes stay on this path. Desktop
polling, manual Refresh, and explicitly live captures can use the Claude native
fallback on authentication failures. Offline captures cannot launch it. Claude
can refresh its own tokens; its quota-only response omits observation age. The
collector attaches the original `cachedUsageUtilization.fetchedAtMs` only when
the cache belongs to the same account and matches the response's windows,
percentages and reset times. Modern scoped weekly windows are normalized through
the existing parser. Newer local snapshots update existing last-known readings
without resetting cooldowns. Those readings remain unconfirmed across restarts;
missing observation age uses the base cadence instead of the standby interval.
Failed native checks back off
for 15 minutes unless manually refreshed. Provider HTTP 429 cooldowns apply even
to manual refresh. Failed reads keep previous observation age. Legacy generic
CLI-probe cache entries are still discarded on load.

| Provider | Request |
| --- | --- |
| Codex | `GET https://chatgpt.com/backend-api/wham/usage`, plus a read-only `GET https://chatgpt.com/backend-api/wham/rate-limit-reset-credits`. Banked credits are displayed and never redeemed. |
| Claude | `GET https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1`, parsing extra usage and read-only `cedar_ember` reset credits (plus cached `.claude.json` fallback). |
| Antigravity | `POST https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary` with body `{}` and user agent `antigravity/cli/1.5.25 Trogdor/<version> (quota monitor)`, including read-only `bankedResets`. The versioned identity is what includes the Gemini buckets. The older unversioned Cloud Code client and the AICode `fetchQuotaStatus` pool do not match `agy /usage`. |
| Grok | Grok 2.0+ Cursor-backed `POST https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage` (when an unexpired `cursor::session` exists) or legacy `GET https://cli-chat-proxy.grok.com/v1/billing?format=credits`, including embedded reset credits. |
| OpenRouter | Current-key metadata, credits, and the model catalog. No completion call. |
| Gemini, Copilot | Observation-only. They are not managed routing providers. |

`parse_antigravity` requires exactly one enabled `gemini-weekly` bucket and
exactly one `gemini-5h` bucket. A disabled five-hour bucket is kept only when
weekly remaining is in `0.0..=0.05` (or the weekly reset is present and the
remaining fraction was omitted as zero). Any other missing, duplicate, or
disabled Gemini pair rejects the summary. A rejected summary does not become
available capacity. Routing still refuses unknown or stale quota.

## System-wide shims (`src/shim.rs`)

`trogdor shims` installs executables in `~/.trogdor/shims` and can append an
idempotent `PATH` block to the shell profile. The hot path `trogdor shim <tool>`
reads `active-defaults.json` only. It does not open SQLite, Crew files, or the
OS keychain. New launches of `agy`, `claude`, `codex`, `grok`, and `gemini`
receive the saved profile. Processes that are already running keep the profile
they started with.

Drain-then-Flip stays in memory: two consecutive idle ticks, then 10 seconds
of hysteresis, then the saved default flips. `TROGDOR_BYPASS_SHIM=1`, or an
explicit provider home variable, skips the saved default for that invocation.
`INV-SHIM-01` rejects symlink ancestors on the destination profile.
`INV-SHIM-02` keeps that profile inside an allowed root. A symlinked shell
profile is skipped and printed for a manual edit. `~/.trogdor` is mode `0700`.
`active-defaults.json` and its lock are mode `0600`. The lock is opened with
`O_NOFOLLOW` on Unix. Shim scripts are mode `0755` inside that private directory.

Shim inspection separates shell configuration from inherited process resolution.
`ShellConfigured` requires all five scripts and the exact current managed block
at the end of every targeted regular profile. It never synthesizes or mutates
the process PATH, executes profiles, or claims that another terminal has reloaded.
Per-tool `path_state` remains the observed process result. Missing scripts or
damaged/shadowed profile blocks remain `NeedsPath`; actual resolution is `Active`.

## Maestro integration & dual-mode seamless rollover (`src/maestro.rs`, `src/shim.rs`)

`src/maestro.rs` is the only writer of Maestro provider `customPath` values, in
`maestro-agent-configs.json`. Gemini's tool type is `gemini-cli`. There is no
`gemini` key. `trogdor shims maestro status|enable|disable|agents|clear-route`,
the **Maestro** top-level tab (`src/desktop/maestro_view.rs`), **Policies → Maestro**,
and **Settings → System shims** share these helpers. Enable points each provider at
`~/.trogdor/shims/<tool>`. Disable removes those overrides.

Each mutation stores a mode `0600` pre-edit backup under the Trogdor data
directory's `maestro-backups/`, then replaces the config through a temp file,
`fsync`, and `rename` while holding an exclusive lock. Unknown top-level keys
and every other key inside the provider object are copied verbatim. Fleet discovery
reads `maestro-cli list agents --json` / `session list --json` (falling back
read-only to bounded streaming of `maestro-sessions.json` and a private copy of
`stats.db` via `crew::connect` when Maestro is offline) without ever mutating
`maestro-sessions.json` or `maestro-settings.json`. Between-turns switching uses
`maestro-agent-routes.json`, pre-exec turn telemetry (`maestro-turns/<agent-id>.json`),
and `maestro-switch-history.json`.

For seamless cross-account session rollover inside open Maestro tabs, `src/shim.rs`
supports two modes: **Option 1 (`NativeHandshake`)** when `MAESTRO_SESSION_ROLLOVER=1`
is present (emitting a pre-exec `maestro_session_rollover` v1 JSON control frame with
compacted handoff context) and **Option 2 (`ShimAliasingFallback`)** on stock Maestro
(locked, mode-`0600`, LRU-capped `maestro-session-aliases.json` + unbuffered streaming
JSON proxy rewriting session/conversation IDs in-place). `src/maestro.rs` detects
installed Maestro capability via a bounded 64 KiB overlapping stream scan (32 MiB cap,
zero subprocesses, `app.asar` untouched) and reports it in `trogdor shims maestro status`.
Symlinked or corrupt config fails closed. See [`docs/maestro-seamless-switching.md`](maestro-seamless-switching.md).

## Verified updates (`src/updater.rs`)

`check_for_updates` defaults to the latest public stable GitHub Release. The saved
`update_channel` is a strict `stable|rc` enum, defaulting to stable for existing
preferences. CLI `--channel` overrides it without changing the saved preference.
RC reads a bounded list (100 records, 4 MiB) and picks the highest semantic
version among published stable and `rc.N` releases (N > 0), independent of list
order. Drafts, alpha/beta versions and inconsistent prerelease flags are excluded.
The selected version must have a valid platform archive and checksums; an invalid
newer offer does not silently fall back to an older offer. A channel switch clears
the old offer and increments the request generation so late callbacks cannot
restore it. Installation rechecks the channel and refuses non-newer versions.
The fixed feed's 404 or an empty eligible list is `NoPublishedRelease`, exposed as `no_published_release` in CLI JSON
with exit 0. Network errors, rate limits and invalid releases remain errors.
Drafts and CI artifacts are not update offers; a published version must be newer
than `Cargo.toml`'s running version. `download_and_stage_update`
verifies `SHA256SUMS` (64 hex digits, two spaces, basename) against the platform
archive `trogdor-<version>-<os>-<arch>.tar.gz`, then stages it under the data
directory. The digest compare does not return early on the first mismatch.
Symlinks are rejected as the archive, the checksum file, and extract members.
Path escapes and oversize entries are rejected. The client allows only HTTPS
on `github.com`, `objects.githubusercontent.com`, and
`release-assets.githubusercontent.com`.

An in-place swap exists on macOS only, and only for `Trogdor.app` in
`/Applications` or `~/Applications` when the parent is writable and the path
is not a symlink. `/usr/bin/codesign --verify --deep --strict` must succeed,
and the signature identifier must be `dev.trogdor.desktop`. Linux and Windows
keep the verified archive and do not replace the running binary.
`Store::require_live` refuses a demonstration store before any download.
The updater does not open `state.sqlite3`, `active-defaults.json`, or account
credentials. `--yes` is required when install has no terminal. Automatic launch
checks never install by themselves. A desktop replacement uses the hidden
`--wait-for-desktop-lock` flag to wait at most 30 seconds for the old owner before
opening its window or monitor. `service::desktop_lock_with_wait` retries only
lock contention; ordinary starts retain immediate duplicate-instance rejection.

## Platform verification status

Local verification uses macOS: hidden Iced/wgpu captures, layout audits, and
`cargo fmt --check`, `cargo test --locked --all-targets --features desktop`, and
`cargo clippy --locked --all-targets --features desktop -- -D warnings`.
Ignored live-provider and real-audio-device tests are separate opt-in checks. The
updater tests do not execute `codesign` or an in-place `.app` swap. The
Maestro tests use a stand-in `agy`, not a live Maestro process or a live
provider.

[`.github/workflows/ci.yml`](../.github/workflows/ci.yml) runs `cargo fmt`,
`cargo test`, `cargo clippy -D warnings`, and a desktop build on
`ubuntu-latest`, `macos-latest`, and `windows-latest`. That matrix is
configured. This checkout had not recorded a completed remote run of it at the
time the shim proof was written. Linux and Windows packaging scripts and
tray/window-icon code exist. Windows runtime presence stays unconfirmed by
design: process inspection does not launch a helper. Notarized distribution,
launch-at-login, OS mouse/keyboard/accessibility, and live provider continuity
remain outside the proof. [SECURITY.md](../SECURITY.md) states the same limits
for the update and file boundaries.

## Explicit account launches

`account_launch` validates the selected `ToolDefault` through the existing shim path validator and captures canonical paths in a bounded, private, five-minute manifest. `account-exec` atomically claims it once, validates it again, resolves the actual provider executable while skipping shims, scrubs inherited provider credentials, and applies the shared profile environment. It never reads a mutable default to choose an account. Unix replaces the trampoline with the provider via `exec`; Windows waits for the native executable. No monitor or second Trogdor window is started. Login, handoff, and account launch share the same terminal-opening helper.

The Accounts UI resolves a current visible account by stable key, prevents duplicate in-flight button actions, and permits explicit launches in either routing mode. Demo and offline capture paths cannot launch providers. Missing executables produce actionable errors. If a terminal cannot be opened, the UI copies a one-use command that expires after five minutes; it does not replay failed provider work.

The macOS desktop path invokes the app executable directly rather than using an application opener that could target a running default instance. A digest of provider and canonical profile path names private per-account desktop storage. Desktop HOME and Chromium user data are isolated. Claude gets a separate desktop-side Claude Code directory; Antigravity gets its own desktop HOME; their initial desktop sign-in is independent of CLI credentials. Codex receives the selected CODEX_HOME. No credential copies, global defaults, or native app profile changes are made by Trogdor. Actual provider authentication and macOS desktop startup remain live validation work, distinct from fake-process regression tests and native Trogdor rendering proof.
