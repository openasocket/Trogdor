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
| Account pool | Merge CLI and desktop accounts by harness/profile; newest duplicate wins; include all eight harness types | Two-registry fixture; malformed-row isolation |
| Routing state | Read active aliases, health, strategy, live runs and handoffs | No active alias is guessed when evidence is missing |
| Original usage sources | Codex, Claude, Grok, Antigravity, Gemini; private/native/approved shared paths | Five-schema fixture and real local-source reads |
| Attribution | Each physical log counted once; shared Claude uses private history/session assignments; ambiguous ownership remains provider-level | Shared-source rotation and ambiguous-owner regression |
| Analysis | 1m/1h/5h/24h previous-period comparisons; 7d totals/buckets; 5m tok/s and 15m tok/min active-span averages | Rolling-window, future-clock, cache and duplicate-stream tests |
| Economics | Input/output/cache/reasoning, cache-hit and savings, top four models, session/turn counts, API-equivalent estimates | Crew pricing-rule snapshot dated 2026-11-28; unpriced models reported, not billed at a fabricated rate |
| Visualizations | Per-provider/account charts, ranked velocity bars, minute burn, daily burn, quota/reset inspector, source coverage | 20-account/eight-provider native captures in Graphite, Paper and Midnight at 980×640 |
| Provider quota | Crew cached aggregate plus account-owned Codex log windows; optional detailed export consumed with original timestamps | Claude/Grok/Antigravity live window parity awaits Crew export; no competing provider probes |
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
