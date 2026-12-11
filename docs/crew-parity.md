# Crew compatibility and telemetry parity

Trogdor collects quota and local usage itself and can also consume Crew's
zero-secret account telemetry. Crew publication is optional. The original export
integration was implemented in Crew `69498ce`, based on `0493177` (0.3.4); a Crew
process with that implementation is needed only for continuous Crew publication.
Without it, Trogdor retains its direct quota and metadata/log paths.

| Capability | Trogdor behavior | Evidence / remaining limitation |
|---|---|---|
| Desktop lifecycle | One desktop executable; monitor and music are threads; singleton per store; Dock updates only when heat changes | Lock/lifecycle tests, native hidden captures; visible Dock interaction is still a manual check |
| Crew ownership | Detect Crew by default; saved UI switch selects Crew compatibility or private Trogdor routing. Crew mode blocks private routing/import/login mutations | Durable preference, failed-save rollback, stale-read and busy-action regressions; CLI still requires explicit `--standalone` |
| Account pool | One searchable grid across Crew and private Trogdor accounts; responsive rows/columns with pagination only when needed, inline expanded detail; OpenRouter cloud account shown first | Ownership stays distinct even when profile IDs match; routing mode does not hide the other inventory |
| Routing state | Read active aliases, health, strategy, live runs and handoffs | No active alias is guessed when evidence is missing |
| Trogdor ownership with Crew mode off | Existing managed-turn selector applies Trogdor thresholds/strategy; durable checkpoints carry context across accounts and approved Codex/Claude/Antigravity providers | Empty managed pools explicitly need setup. Receipt/checkpoint writes are atomic; no takeover of opaque Crew/native sessions, implicit credential copy or automatic replay |
| Original usage sources | Codex, Claude, Grok, Antigravity, Gemini; private/native/approved shared paths | Five-schema fixture and real local-source reads |
| Attribution | Each physical log counted once; shared Claude uses private history/session assignments; ambiguous ownership remains provider-level | Shared-source rotation and ambiguous-owner regression |
| Analysis | 1m/1h/5h/24h previous-period comparisons; 7d totals/buckets; 5m tok/s and 15m tok/min active-span averages | Rolling-window, future-clock, cache and duplicate-stream tests |
| Economics | Input/output/cache/reasoning, cache-hit and savings, observed models (up to 100 per exported account, paged; dashboard shows four), session/turn counts, API-equivalent estimates | Crew pricing-rule snapshot dated 2026-11-28; unpriced models reported, not billed at a fabricated rate |
| Visualizations | High-res 6-timeframe GPU charts (`1h`/`24h`/`7d`/`30d`/`90d`/`1y`), Actual vs Rolling avg, fullscreen hearth flame with 3D wind compass, 10 GPU milestone celebrations, expandable tiles, limits, models, source coverage, and 4-view status-bar/tray switcher (`Token burn`, `Resets`, `Maestro`, `Accounts`). Five themes ship with per-theme flame palettes: Graphite, Paper, Midnight, Dre-Synth, and Pedurple | 20-account/eight-provider native captures across themes at 980×640 and 1100×720, plus 24-check E2E desktop smoke suite and hidden 2560×1600 celebration captures |
| Provider quota | Trogdor reads Claude, Codex, Antigravity, Grok, Gemini and Copilot quota APIs in-process. Gemini and Copilot support monitoring only, not managed routing. Antigravity posts to `daily-cloudcode-pa.googleapis.com` `retrieveUserQuotaSummary` | Crew is optional metadata. Desktop Claude checks use an isolated native quota-only fallback after keychain lock or HTTP 401/403. Claude may refresh its own credentials; no inference or MCP work is requested. Native readings remain last known, with original cache age when validated |
| OpenRouter | Read existing Crew/environment credentials in process; key spend, credits, limits, catalog, minute spend differences, optional model history | Real key/credit/catalog GETs succeeded; this key received HTTP 403 for management analytics. No inference, key writes or shell subprocesses |
| Other providers | All registered account summaries remain visible; Crew’s supported collectors publish their actual capability/status | Unsupported, pending, unavailable and sign-in-required states remain distinct |
| Music | Both supplied MP3s compiled into the executable; enable, track and volume saved; looping Grove defaults to 20% | Full decode/loop tests plus silent real-device start/switch/stop test |

## Ownership and data integrity

The observer never opens Crew source databases with SQLite. It reads stable bounded
copies of the database and WAL into a private temporary directory, then queries the
copy read-only. This avoids SQLite creating or modifying Crew shared-memory files.
Symlinked ledgers/sidecars and escaping log links are rejected. A malformed account
row does not suppress healthy rows. An unreadable sole ledger retains the previous
UI snapshot; when another valid ledger exists, available data is shown with a notice.

Crew records are never treated as permission to mutate its setup. Source account
credentials, native aliases and shell configuration remain in place. Explicit standalone selection in Routing/Settings or at launch uses Trogdor’s own profiles and existing routing implementation.
A pre-existing Trogdor daemon for the same store is asked to stop before the desktop
starts its embedded monitor; Crew processes are never stopped or restarted.

The scanner bounds file count (`12,288` total, `4,096` per provider, `50,000`
directory entries per source), bytes per scan (`128 MiB`), records (`100,000`
total, `12,000` per file), line size (`1 MiB`), and directory traversal.
It skips oversized lines, waits for complete appended lines, reads newest files
first, and marks capped/unreadable coverage partial. Cold indexing progresses across
refreshes. Warm reads skip unchanged bytes; every refresh recomputes time windows.

A failed, missing or older detailed quota export cannot freshen or erase the cached
window observation. Snapshot freshness and source quota age are distinct.
No token runway is invented from subscription percentages. Published rates match Crew’s reported analysis; local-log fallback retains its own
explicit five-minute tok/s and 15-minute pace calculations. Stale published rates
are not presented as current.

## Shared telemetry contract

Crew writes `account_telemetry_cache` in its existing private WAL ledger, with
schema version 1 and one bounded JSON DTO per account. Publication is transactional,
limited to 200 rows / 64 KiB per row / 2 MiB per batch. Filtered refreshes preserve
other accounts; older collections cannot replace newer observations; removed
profiles are not resurrected. Crew’s desktop exporter collects sequentially every
15 seconds after each pass, sharing Crew’s 45-second quota cache and four-probe
limit; Trogdor’s independent schedules below do not change those Crew settings.
There is no new daemon, port or credential migration.

Trogdor reads private DB/WAL copies, validates the envelope and account identity,
and retains original usage and quota timestamps. It uses Crew account totals only
when every account for a provider is covered; otherwise provider totals stay on
local logs with an explicit partial-coverage message. Logs and their published
counters are never added together. Five-hour composition/model/value analysis and
minute graphs are explicit DTO fields, independent of provider quota windows.

The former native Claude probe preserved the default macOS Keychain namespace.
Explicitly setting `CLAUDE_CONFIG_DIR` to the default path had selected a different
namespace and falsely reported sign-in required. Managed profiles retain their
own concrete paths and credentials. A directory identity change invalidates the
short native probe; running sessions are untouched.

Real read-only checks returned native Claude weekly limits, Codex weekly limits,
and both Antigravity accounts’ five-hour/weekly model-group windows. Claude’s
`five_hour` response was null; Codex supplied only a weekly window. The UI explains
unreported five-hour windows. Two separate Claude profiles reported sign-in
required. No provider inference or login was performed.

The legacy optional `active-accounts/telemetry-cache.json` reader remains for
compatibility. Ledger integration superseded that JSON-only cache.

## Verification limits

Local validation uses macOS, one user, 20 account fixtures, 20-session routing
limits and four standalone quota probes. Captures prove native rendering/layout,
not full keyboard, accessibility or visible Dock interaction. The real observer
read 10 accounts, five providers and 428 files, with changing totals across eight
polls and no child processes. Release warm reads were 62–97 ms between inventory
rescans; a measured inventory rescan took 1,022 ms. Work runs off the UI thread.
No live sign-in, credential import or paid model inference was performed.
Linux/Windows desktop runtime and notarized distribution remain unverified. The
`v0.1.11` status below is the current boundary. It does not replace the measured
macOS timings in this section.

## Unified accounts and OpenRouter

Providers is a separate top-level page in both routing modes. It includes every
provider present in either inventory, plus the OpenRouter connection entry. Detail
shows each source’s 24h/7d token totals, minute velocity, hour/day charts, unassigned
usage and links to account limits. Source totals are not added together across
Crew and private profiles. The same provider hue identifies grid cards, expanded
accounts, graphs and quota bars; status semantics remain separate.

The palette is adapted from Crew’s `ProviderAccountColors.css`: Claude clay,
Codex sage, Antigravity blue, Copilot violet, Gemini iris, Grok graphite, OpenCode
stone, Pi honey and OpenRouter olive. These are brand-inspired accents, not claims
of official brand hex values. Theme-aware text and accents meet 4.5:1 contrast on
normal, tinted and hovered surfaces. Provider names remain visible identifiers.

Accounts is the initial desktop page in both modes. Crew/private accounts have
separate stable identity prefixes; both remain visible when the routing toggle
changes. Tiles show provider, owner, dual 5h + weekly remaining quota, reset credits,
recorded use, pace and seven-day burn, plus inline `+ Add account`. Expansion
stays on the same page with Usage, Limits, Models and Routing tabs. OpenRouter opens
on Balance & models with account credit, key budget and the catalog visible together.
An explicitly null key cap is distinct from an unknown limit or unavailable credits.
The searchable model dropdown contains the complete returned catalog, with a bounded
scrolling menu. Selecting a model reveals its ID, context size and input/output prices;
the choice is for inspection only. Background metadata refreshes preserve the selected
ID and refresh its details; removing a model clears its selection. Crew mode ON/OFF is always in the header;
the existing saved transition/rollback mechanism still owns engine changes.

OpenRouter uses the same environment variable and OS credential service as Crew
(`OPENROUTER_API_KEY`, `ai.crew.inference` / `openrouter`). It recognizes the narrow
native Keychain-reference form used in shell configuration without executing the
shell. When that reference is inaccessible, it tries Crew's ordered literal-file
fallback, labels the actual source and explains the fallback. Invalid inherited
environment credentials block fallback. `CREW_DISABLE_SHELL_ENV_FALLBACK` is honored.
No keys, response labels, user/workspace IDs or key hashes are serialized or logged.
A process-random, memory-only credential tag discards retained account data when the
resolved credential changes. Periodic Keychain reads cannot raise authentication UI.

The app issues read-only HTTPS GETs to fixed OpenRouter endpoints every minute by
default; Settings → Refresh rates can increase that interval to one day.
Redirects, proxies and transport retries are disabled; each response is bounded to
8 MiB, the catalog to 4,096 entries and activity to 20,000 rows. One refresh runs at
a time; local usage scans default to five seconds and never start inference. Failed sections
retain their own observation timestamps. No cloud cache is written to disk.

- [Current-key metadata](https://openrouter.ai/docs/api/api-reference/api-keys/get-current-api-key): lifetime/daily/weekly/monthly key usage, limits, tier and expiry.
- [Credits](https://openrouter.ai/docs/api/api-reference/credits/get-remaining-credits): account-level balance, kept separate from a key's budget.
- `/models/user`, falling back to `/models`: searchable model availability and per-million input/output pricing. A public fallback is labeled beside the model dropdown; an empty key-specific catalog remains empty instead of being replaced with public availability. Availability is never counted as measured use.
- [Activity](https://openrouter.ai/docs/api/api-reference/analytics/get-user-activity-grouped-by-endpoint): optional management-key analytics; seven completed UTC days, across account keys, explicitly separate from current-key spend.

Where management analytics is unavailable, existing Crew `usage_attempts` metadata
provides recorded model use when present. Records are read from private DB/WAL copies,
deduplicated by operation/attempt and bounded to 20,000 recent attempts. Unknown and
estimated costs are excluded from provider-reported charges; missing tokens are
labeled unreported. Neither source can reconstruct unpublished historical requests.
Current-key spend differences build in memory after two successful scheduled reads.
Gaps over the configured API interval plus 90 seconds, counter decreases and backwards
clocks break the series. Changing the API interval starts a new series;
there is no invented burn rate across an outage.

`cargo run --bin trogdor -- openrouter-status` prints sanitized account/activity JSON
for diagnosis, without opening a private store or touching Crew configuration.

## Independent collection and account lifecycle (current)

`quota.rs` owns collection, at most four direct HTTPS reads concurrently; local
incremental transcripts own burn/analysis. Existing Crew publications remain an
optional source, retaining their actual observation age if a direct read fails.
Native config and registered Crew account paths are read without migrating auth or
modifying Crew routing. Desktop Claude checks recover from keychain lock or
HTTP 401/403 using the exact account's native client in an isolated environment.
It can refresh its own credentials, but receives only quota control messages.
Two native clients at most share the four-probe limit. Other adapters stay
in-process, and HTTP 429 retains its cooldown. Unavailable readings preserve
previous age; native readings without an age remain last known. Interactive
Claude recovery is an explicit **Open Claude** action.

Claude uses its account-scoped OAuth usage endpoint (`?cedar_ember=1&skip_spend=1`,
including read-only `cedar_ember` reset credits and extra usage); Codex uses
account-scoped Wham usage plus a read-only reset-credits companion (`rate-limit-reset-credits`)
that is never redeemed. Antigravity posts `{}` to
`https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary`
with user agent `antigravity/cli/1.5.25 Trogdor/<version> (quota monitor)`,
including read-only `bankedResets`. That versioned identity is what includes the
Gemini buckets. The older unversioned Cloud Code client omits them, and the AICode
`fetchQuotaStatus` pool does not match `agy /usage`, so neither can substitute. A
disabled `gemini-5h` bucket is kept only when `gemini-weekly` has at most 5%
remaining (`0.0..=0.05`). Any other missing, duplicate, or disabled Gemini pair
rejects the summary. Grok 2.0+ queries Cursor's read-only
`DashboardService/GetCurrentPeriodUsage` endpoint when an unexpired `cursor::session`
is present, falling back to `cli-chat-proxy.grok.com/v1/billing?format=credits`
(including embedded reset credits); Gemini and Copilot use their read-only quota
endpoints. These provider interfaces can change and missing/invalid responses
never imply available capacity.

Credential files are bounded, symlink-safe reads; OS credential access is quiet and
in process. Locked or inaccessible credentials are reported without automatically
refreshing tokens, changing ACLs or starting a sign-in flow. Last-known limits
remain visible with their original age and source. No copied credentials are stored
in snapshots.

Accounts now have reversible local removal and restoration. Managed profiles are
removed from selection transactionally; their credentials, live leases and
conversation history remain. Antigravity joins the managed provider enum, discovery,
private profile setup, native quota validation and durable ACP context handoffs.
Unknown limits never authorize routing, even if a local budget is configured.

## All-provider visuals and client-aware routing

The shared account allowance cards and provider quota gauges render every observed
provider type: Claude, Codex, Antigravity, Gemini, Grok, OpenCode, Pi, Copilot and
OpenRouter. Windows retain their provider labels, freshness and reset timestamps;
OpenRouter credits and key budgets remain distinct dollar measurements. Missing
limits stay unavailable. Generic visualization support does not imply that every
provider publishes every allowance or that it has a managed routing adapter.

Managed adapters currently cover Claude, Codex and Antigravity. Global exclusions
and directed client/source rules govern those adapters. Native clients remain pinned;
user-initiated managed transfers require exported/pasted context and exact route
review. Maestro can use the same contract through `--client maestro`. The macOS menu
shows all monitored types while labeling Trogdor/Crew ownership and provisional
per-client next routes. Crew's running sessions and configuration are not changed.

## v0.1.11 shims, Maestro rollover, updates, and platform status

`src/shim.rs` is the system-wide default switch on macOS and Linux. Windows
rejects POSIX shim installation before file mutation and uses native provider
executables. `trogdor shims install` writes
executables under `~/.trogdor/shims` (directory mode `0700`, scripts mode
`0755`) and can append an idempotent `PATH` block. The hot path reads
`active-defaults.json` and does not open SQLite, Crew files, or the OS
keychain. Drain-then-Flip is in memory: two idle ticks, then 10 seconds.
`TROGDOR_BYPASS_SHIM=1` skips the saved default. Symlinked shell profiles are
not rewritten.

`src/maestro.rs` pins Maestro provider binaries to those shims by writing
`configs[<toolType>].customPath` in `maestro-agent-configs.json`. Gemini's
tool type is `gemini-cli`. Each edit saves a mode `0600` backup, then replaces
the file with `fsync` and `rename` under an exclusive lock. Unrelated keys are
copied. Maestro is not restarted and `maestro-sessions.json` is never mutated
(only streamed read-only as an offline fallback when `maestro-cli` is unavailable,
alongside a private read-only copy of `stats.db`). Between-turns switching uses
per-agent routes (`maestro-agent-routes.json`), pre-exec turn telemetry
(`maestro-turns/`), switch history (`maestro-switch-history.json`), and dual-mode
seamless session rollover (`NativeHandshake` via `MAESTRO_SESSION_ROLLOVER=1` or
`ShimAliasingFallback` via `maestro-session-aliases.json` + streaming JSON proxy).
`trogdor shims maestro status|enable|disable|agents|clear-route`, the **Maestro**
tab, **Policies → Maestro**, and **Settings → System shims** call the same functions.

`src/updater.rs` checks GitHub Releases and installs only after `SHA256SUMS`
matches the platform `trogdor-<version>-<os>-<arch>.tar.gz`. macOS in-place
install also requires `codesign --verify --deep --strict` and bundle id
`dev.trogdor.desktop`, and only for a writable `Trogdor.app` in
`/Applications` or `~/Applications`. Linux and Windows keep the verified
archive. Demonstration stores cannot update. Details and the private-report
path are in [SECURITY.md](../SECURITY.md).

Automatic updates mean one check on launch, not unattended installation. An empty
selected release channel shows **No published release**; drafts and CI artifacts
do not count. Stable is the default; Settings → About can opt into `rc.N` prereleases, and CLI
`--channel rc` overrides the saved preference for one command. RC also offers
newer stable releases. Both channels require the same checksums and signature. Automated public
releases require Apple Developer ID and notarization repository secrets
(`.github/workflows/release.yml`). Desktop relaunch waits for the old process's
store lock before creating the replacement window.

Local macOS verification includes hidden Iced/wgpu captures and the locked Rust
format, all-target desktop test, and Clippy checks documented in the README.
Live-provider and real-audio-device tests are separate opt-in checks.
`tests/updater.rs` does not run `codesign` or swap an
`.app`. Maestro tests use a stand-in binary, not a live Maestro or provider
process. CI in `.github/workflows/ci.yml` runs tests, strict linting, and builds
on Ubuntu, macOS, and Windows. These checks cover native process lifecycle and
isolated fixtures, not live provider sessions or Windows/Linux GPU rendering.
Notarized distribution, launch-at-login, and live provider continuity remain
separate verification steps.

## Account launch controls

Accounts now exposes explicit Launch CLI and Launch desktop controls independently of routing ownership. Launch CLI supports the five shim providers with an immutable selected profile and shared terminal-launch code. Concurrent account processes remain pinned when the system default changes. These manual native sessions do not create managed routing reservations. Launch desktop supports separate per-account macOS app profiles for installed Claude, Codex, and Antigravity; Claude/Antigravity may require their own initial desktop sign-in. Other desktop providers/platforms remain unavailable with an explanation. No provider login or inference is exercised by automated checks.

The provider-default feature remains named **Set as system default**. It writes only the selected provider's shim default. It does not replace native provider credentials, change account launch targets, or repoint existing processes.
