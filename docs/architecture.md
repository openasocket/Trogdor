# Account control, independent of the window

```mermaid
flowchart LR
  native[Native CLI allowances and local logs] --> monitor[Background monitor]
  monitor --> db[(SQLite: accounts, observations, policy)]
  ui[Iced dashboard] <--> db
  launch[trogdor run] --> select[Transactional selection and reservation]
  db <--> select
  select --> child[Native CLI with a concrete profile path]
  db --> fire[Token rate → shader and OS icon]
```

One Rust package deliberately keeps the first version small. The library contains model, profiles, store, provider and service modules. The CLI and desktop share that library. SQLite WAL is the local control plane; there is no unauthenticated TCP API or separate IPC protocol. The monitor uses an OS file lock and a heartbeat. The desktop can close independently of the monitor.

## Relationship to Crew

Analysis used the sibling Crew checkout at commit `8c00659`, principally `crates/crew-core/src/harness/registry.rs` and the orchestration layer. Crew couples account pool management, telemetry, profile provisioning, shell aliases, and some stop/resume behavior to a much broader agent system. Trogdor implements the narrower account-management path independently; it does not import personas, prompts, agent orchestration, native-profile repointing, or broad credential migrations.

The reviewed Crew code used a fixed 95% selection threshold and a summary that could prioritize the primary allowance. Trogdor evaluates every reported window against configurable global/window thresholds. A process receives its concrete profile directory at spawn time, so selecting a different account never changes credentials underneath a running process.

The reviewed Crew implementation includes Unix-specific profile/shell and PTY paths. This version avoids those dependencies in the core. Windows executes native `.exe` files directly rather than attempting to reinterpret npm command scripts.

## Crew participation

The repository requires all five enabled Codex Crew skills. Their direct
application, follow-up findings, and proof are recorded in
[Crew workflow](crew-workflow.md). The consultations below are an additional,
separate source of feedback; their status does not stand in for skill use.

Actual Maestro `ask` consultations, not role-play:

| Reviewer | Applied guidance |
|---|---|
| Rainmaker-Antigravity | Small standalone routing core, explicit provider capabilities, isolated sign-in, independently running monitor. Its suggestion to defer fire was declined because fire is an explicit product requirement. |
| Propellerhead-AntiGravity | Evaluate all quota windows; transact selection/reservation; keep unknown separate from zero; switch at safe launch boundaries; no blind replay. SQLite control state replaces the suggested additional IPC layer. |
| Hipster-AntiGravity | Separate burn from quota, warm charcoal/copper UI, explicit unknown states, clean CLI stdout. Reviewed the actual GPU capture; fixed its clipped gutter, misleading zero-capacity hero, sticky add form, policy edit loss, and sparse CLI status. |
| EdgeLord-AntiGravity | Reviewed trust boundaries and failure paths. Fixed lost limits after failed probes, destructive renewal failure, log type/size/link handling, parser overage handling, schema compatibility and executable discovery. Added regression coverage. |
| NeckBeard-Antigravity | Final read-only core review timed out after 240 seconds. Not counted as completed review. The local NeckBeard skill guided implementation, but no independent approval is claimed. |

## Invariants and tradeoffs

- Account names are validated path components. Profile environment overrides and inherited provider API credentials are scrubbed before native invocation. Credential files are not copied or inspected.
- A successful native login marks the profile as authenticated. It does not assert an eternally valid credential; provider probe failures still block Codex automatic routing.
- All known windows bind, including local budgets. Incomplete observations retain last-known windows and cannot auto-route. A later fresh complete response replaces the retained state.
- UTC observation time, provider reset time, and policy freshness determine eligibility. Out-of-order observations cannot overwrite newer ones.
- IMMEDIATE SQLite transactions serialize decisions. Dry runs roll back. A one-shot manual next choice precedes the strategy but still needs fresh available capacity.
- Heartbeats reserve ordinary concurrent launches. Existing child processes survive bookkeeping failures. Expired lease recovery is best-effort, not a hard process-count/security boundary after sleep or wrapper death.
- Local scans cap directory depth, entries, bytes, and record size; reject final symlinks/FIFOs; deduplicate Claude messages. Incomplete scans cannot authorize local-budget routing. This is not a sandbox against a hostile process running as the same OS user, including ancestor-directory swap races.
- Budgets are soft routing thresholds. The monitor neither estimates the cost of a future command nor aborts a running command at a threshold.
- Native provider output is untrusted parser input. Provider errors are summarized without exposing raw protocol or credential payloads.

No repository docs/code convention conflict existed in the initial empty repository. Differences from Crew are intentional product decisions, not promises that every Crew adapter was ported.
