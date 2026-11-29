# Crew compatibility and telemetry parity

The Trogdor implementation is complete for local account monitoring, visual analysis,
embedded monitoring, single-executable packaging and bundled music. Detailed quota
parity has one external dependency: Crew must publish its in-memory vendor windows.
The proposed export patch is included here but has not been applied to Crew.

Baseline inspected: Crew `2cbfad48468216edfc395ff179aea8cf85e865ad`, principally
`crates/crew-core/src/harness/registry.rs`, `telemetry.rs` and `harness/mod.rs`.

| Capability | Trogdor behavior | Evidence / remaining limitation |
|---|---|---|
| Desktop lifecycle | One desktop executable; monitor and music are threads; singleton per store; Dock updates only when heat changes | Lock/lifecycle tests, native hidden captures; visible Dock interaction is still a manual check |
| Crew ownership | Detect Crew by default; saved UI switch selects Crew compatibility or private Trogdor routing. Crew mode blocks private routing/import/login mutations | Durable preference, failed-save rollback, stale-read and busy-action regressions; CLI still requires explicit `--standalone` |
| Account pool | One searchable grid across Crew and private Trogdor accounts; six tiles/page, inline expanded detail; OpenRouter cloud account shown first | Ownership stays distinct even when profile IDs match; routing mode does not hide the other inventory |
| Routing state | Read active aliases, health, strategy, live runs and handoffs | No active alias is guessed when evidence is missing |
| Trogdor ownership with Crew mode off | Existing managed-turn selector applies Trogdor thresholds/strategy; durable checkpoints carry context across accounts and approved Codex/Claude providers | Empty managed pools explicitly need setup. Receipt/checkpoint writes are atomic; no takeover of opaque Crew/native sessions, implicit credential copy or automatic replay |
| Original usage sources | Codex, Claude, Grok, Antigravity, Gemini; private/native/approved shared paths | Five-schema fixture and real local-source reads |
| Attribution | Each physical log counted once; shared Claude uses private history/session assignments; ambiguous ownership remains provider-level | Shared-source rotation and ambiguous-owner regression |
| Analysis | 1m/1h/5h/24h previous-period comparisons; 7d totals/buckets; 5m tok/s and 15m tok/min active-span averages | Rolling-window, future-clock, cache and duplicate-stream tests |
| Economics | Input/output/cache/reasoning, cache-hit and savings, all observed models (paged per account; dashboard shows four), session/turn counts, API-equivalent estimates | Crew pricing-rule snapshot dated 2026-11-28; unpriced models reported, not billed at a fabricated rate |
| Visualizations | Per-provider/account charts, ranked velocity bars, minute burn, daily burn, expandable tiles, limits, models, source coverage | 20-account/eight-provider native captures in Graphite, Paper and Midnight at 980×640 |
| Provider quota | Crew cached aggregate plus account-owned Codex log windows; optional detailed export consumed with original timestamps | Claude/Grok/Antigravity live window parity awaits Crew export; no competing provider probes |
| OpenRouter | Read existing Crew/environment credentials in process; key spend, credits, limits, catalog, minute spend differences, optional model history | Real key/credit/catalog GETs succeeded; this key received HTTP 403 for management analytics. No inference, key writes or shell subprocesses |
| Other providers | OpenCode/Pi/Copilot account and ledger summaries remain visible | Live token/quota adapters absent in the inspected Crew collector, not fabricated here |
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

The scanner bounds file count (512 total, 128 per provider), bytes per scan (128 MiB),
records (100,000 total, 12,000 per file), line size (1 MiB) and directory traversal.
It skips oversized lines, waits for complete appended lines, reads newest files
first, and marks capped/unreadable coverage partial. Cold indexing progresses across
refreshes. Warm reads skip unchanged bytes; every refresh recomputes time windows.

A failed, missing or older detailed quota export cannot freshen or erase the cached
window observation. Snapshot freshness and source quota age are distinct.
No token runway is invented from subscription percentages. The five-minute tok/s rate
becomes zero after five quiet minutes, rather than inheriting Crew’s older 15-minute
rate fallback; the separate 15-minute pace remains explicitly labeled.

## Detailed quota bridge awaiting Crew authorization

The provider overview does not close this integration gap. A live metadata read on
2026-11-29 found cached aggregates but no detailed windows for Claude or Antigravity,
and only an older weekly Codex window. No live window parity is claimed for these
observed Crew accounts. The Limits tab now states the missing source explicitly.
Standalone Codex supports a provider probe; older account log windows no longer
overwrite its newer observation. Claude standalone still has local-budget support
only, and Antigravity is observed rather than a standalone routing adapter.

[crew-telemetry-export.patch](crew-telemetry-export.patch) adds a bounded private
atomic JSON export after Crew’s existing telemetry collector. It does not start
additional probes or change routing. Trogdor consumes schema version 1 from
`CREW_CONFIG_DIR/active-accounts/telemetry-cache.json`, preserving each observation’s
time and rejecting malformed identities/windows. The proposed patch currently
publishes to Crew’s standard home-based active-accounts directory; custom config
placement must be reconciled during Crew integration.

`git apply --check` passes against the inspected Crew checkout. This is **not** a
compiled, installed or running Crew integration. Applying it is outside the current
Maestro write grant; Crew must be authorized and tested separately before claiming
full live vendor-window parity. The current Trogdor app remains useful without it:
original local token burn, analysis, account metadata and ledger summaries work.

## Verification limits

Local validation uses macOS, one user, 20 account fixtures, 20-session routing
limits and four standalone quota probes. Captures prove native rendering/layout,
not full keyboard, accessibility or visible Dock interaction. The real observer
read 10 accounts, five providers and 428 files, with changing totals across eight
polls and no child processes. Release warm reads were 62–97 ms between inventory
rescans; a measured inventory rescan took 1,022 ms. Work runs off the UI thread.
No live sign-in, credential import or paid model inference was performed.
Linux/Windows runtime and notarized distribution remain unverified.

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
changes. Tiles show provider, owner, recorded use, pace and seven-day burn. Expansion
stays on the same page with Usage, Limits, Models and Details tabs. OpenRouter opens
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

Every minute the app issues read-only HTTPS GETs to fixed OpenRouter endpoints.
Redirects, proxies and transport retries are disabled; each response is bounded to
8 MiB, the catalog to 4,096 entries and activity to 20,000 rows. One refresh runs at
a time; the five-second local inventory poll never starts inference. Failed sections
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
Current-key spend differences build in memory after two successful minute refreshes.
Gaps over 150 seconds, counter decreases and backwards clocks break the series;
there is no invented burn rate across an outage.

`cargo run --bin trogdor -- openrouter-status` prints sanitized account/activity JSON
for diagnosis, without opening a private store or touching Crew configuration.
