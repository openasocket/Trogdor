# Claude Quota Accuracy & Maestro Seamless Between-Turns Switching

> **Status:** Reconciled architectural specification & invariant contract (`INV-CLAUDE-ID-01..03`, `INV-MAESTRO-01..07`)  
> **Scope:** Trogdor core (`src/quota.rs`, `src/quota/native_claude.rs`, `src/crew.rs`, `src/handoff.rs`, `src/shim.rs`, `src/maestro.rs`, `src/cli.rs`) and desktop UI (`src/desktop/accounts.rs`, `src/desktop/maestro_view.rs`, `src/desktop/views.rs`, `src/desktop/main.rs`).  
> **Design rule:** Zero dropped transactions, zero credential leakage, fail-closed routing, fail-open hot-path execution, and strict separation between Maestro-owned files and Trogdor-owned routing state.

---

## 1. End-to-End Architecture Overview

```mermaid
flowchart LR
  subgraph QuotaAndIdentity["Track A: Claude Quota & Identity"]
    api["Anthropic OAuth / Native Claude CLI\n(src/quota.rs, src/quota/native_claude.rs)"]
    cj[".claude.json (read-only)\noauthAccount.{accountUuid, organizationName, displayName}\ncachedUsageUtilization"]
    crew["Crew / Standalone Observer\n(src/crew.rs)"]
    handoff["Failover Recommender & CLAUDE_UUID_CACHE\n(src/handoff.rs)"]
    api --> crew
    cj --> api
    cj --> crew
    cj --> handoff
    crew --> handoff
  end

  subgraph MaestroControl["Track B: Maestro Fleet & Switching"]
    mcli["maestro-cli (read-only discovery)\nlist agents --json / session list --json"]
    fallback["Read-only maestro-sessions.json\nstreaming fallback (when CLI offline)"]
    mdb["Maestro stats.db via crew::connect\n(private DB+WAL copy, READ_ONLY) & maestro-groups.json"]
    coord["Fleet & Between-Turns Switch Engine\n(src/maestro.rs)"]
    routes["<data_dir>/maestro-agent-routes.json\n(src/shim.rs, 0600, locked atomic rename)"]
    hist["<data_dir>/maestro-switch-history.json\n(src/maestro.rs, 0600, 512 KiB / 200 cap)"]
    mupdate["maestro-cli update-agent --provider ...\n--convert --accept-translation-limitations --json"]
    mcli --> coord
    fallback -.->|"CLI offline"| coord
    mdb --> coord
    handoff --> coord
    coord --> routes
    coord --> hist
    coord -->|"Idle cross-provider only"| mupdate
  end

  subgraph HotPath["Hot Path: Per-Turn Shim Execution (src/shim.rs)"]
    maestro_app["Maestro Desktop / CLI\nspawns ~/.trogdor/shims/<tool>\nwith MAESTRO_CALLER_AGENT_ID"]
    shim["trogdor shim <tool> -- [args...]\n(single-read attribution, no SQLite, zero stdout noise)"]
    turns["<data_dir>/maestro-turns/<agent-id>.json\n(0600, 16 KiB cap, PID written pre-exec)"]
    child["Unix exec() -> Real Provider CLI\n(concrete profile env pinned)"]
    maestro_app --> shim
    routes -.->|"read-only lookup"| shim
    shim --> turns
    shim --> child
    turns -.->|"in-process is_turn_pid_alive"| coord
  end

  subgraph DesktopUI["Track C: Desktop Surfaces"]
    acct_ui["Accounts View\n(src/desktop/accounts.rs)"]
    m_ui["Maestro View\n(src/desktop/maestro_view.rs)"]
    nav["Navigation, App Workers & maestro_failed_switches\n(src/desktop/views.rs, src/desktop/main.rs)"]
    crew --> acct_ui
    coord --> m_ui
    acct_ui --> nav
    m_ui --> nav
  end
```

Two independent user problems share one root boundary: **identity-accurate capacity decisions feeding zero-disruption turn routing**.

1. **Track A (Claude quota & duplicate identity):** Trogdor parses both Anthropic's legacy keyed quota payloads and modern `limits[]` / `*_precise` payloads fail-closed, tolerates bounded reset-timestamp and rounding jitter when binding native CLI responses to `.claude.json` observation times, detects when two local profiles authenticate to the same Anthropic `accountUuid`, and excludes duplicate-UUID siblings from failover recommendations and exhaustion counts.
2. **Track B (Maestro compatibility & seamless between-turns switching):** `src/maestro.rs` pins provider `customPath` entries in `maestro-agent-configs.json` to `~/.trogdor/shims/<binary>`. Extending that into per-agent account and cross-provider switching combines:
   - per-agent route overrides and opt-outs (`maestro-agent-routes.json`, owned by `src/shim.rs`) taking precedence over system-wide `active-defaults.json`,
   - zero-overhead, zero-stdout turn liveness telemetry (`maestro-turns/<agent-id>.json`, owned by `src/shim.rs`) written right before Unix `exec()`,
   - strictly read-only Maestro fleet discovery (`src/maestro.rs`) with a read-only `maestro-sessions.json` streaming fallback when `maestro-cli` is offline (never mutating `maestro-sessions.json`), and
   - an explicit between-turns switch executor (`src/maestro.rs::execute_maestro_agent_switch`) that applies same-provider route flips or cross-provider `maestro-cli update-agent --convert` transitions **only when the target agent is verified idle between turns**, rolling back cleanly on any failure without auto-replay.

---

## 2. Claude Quota Accuracy & Duplicate-Identity Invariants (`INV-CLAUDE-ID-01..03`)

### 2.1 Invariant Registry

| ID | Invariant | Enforcement Point |
| --- | --- | --- |
| **`INV-CLAUDE-ID-01`** | **Exact Quota Representation & Bounded Jitter Confirmation.** `parse_claude` accepts both legacy named objects (`five_hour`, `seven_day`, `seven_day_oauth_apps`, `seven_day_opus`, `seven_day_sonnet`, `model_scoped`) and modern `limits[]` entries (`five_hour`, `weekly_all`, `weekly_scoped`), preferring `utilization_precise` / `percent_precise` (failing closed on any non-null invalid precise value) before falling back to `utilization` / `percent`. `attach_observed_time` tolerates Anthropic reset jitter (`RESET_JITTER_TOLERANCE_MS = 5_000` ms) and sub-percent rounding drift (`WINDOW_PCT_MATCH_TOLERANCE = 0.6` pct), while enforcing strict `oauthAccount.accountUuid == cachedUsageUtilization.accountUuid`, `0 < fetchedAtMs <= now`, `reject_symlink_ancestors`, and `FRESH_NATIVE_CONFIRM_WINDOW_MS` (`120_000` ms). | `src/quota.rs::parse_claude`, `src/quota.rs::claude_pct`, `src/quota/native_claude.rs::cached`, `src/quota/native_claude.rs::attach_observed_time` |
| **`INV-CLAUDE-ID-02`** | **Zero-Secret Identity Extraction & Failover Exclusion.** Provider identity metadata (`ClaudeAccountIdentity { account_uuid, org_name, display_name }`) is read exclusively by `quota::claude_account_identity` (`native_claude::read_account_identity`) from the profile's bounded, non-symlink `.claude.json` (`claude_state_path` isolation + `profiles::reject_symlink_ancestors`; native `~/.claude` anchored against `shim::os_home_dir()`). OAuth tokens, refresh tokens, and Keychain items are never read for identity grouping. When two Claude profiles share a non-empty `account_uuid`, `crew::Account.duplicate_identity_of` records the sibling names, and `src/handoff.rs` (`CLAUDE_UUID_CACHE`, `accounts_share_claude_identity`, `recommend_destination`, `is_covered_by_system_default`, `has_same_harness_needing_refresh`, `confirmed_exhausted_count_with_uuids`) treats them as one underlying quota pool. | `src/quota.rs::claude_account_identity`, `src/quota/native_claude.rs::read_account_identity`, `src/crew.rs::mark_duplicate_claude_identities`, `src/handoff.rs` |
| **`INV-CLAUDE-ID-03`** | **Truthful Active / System Default vs. Standby & Primary-Window Semantics.** Account tiles and detail views keep routing ownership (`System default`, `Next default`, `Active` vs `Standby`) orthogonal to quota freshness (`QuotaDisplayState::Fresh`, `Standby`, `Stale`, `Unconfirmed`; `INV-STANDBY-01`). Headline remaining `%` and exhaustion state use general account-wide windows (`primary_quota_limits` / `is_model_scoped_window`) so a saturated model-scoped cap (e.g., `Weekly · Fable = 100%`) never collapses available `All models` capacity to `0% Exhausted`; instead, a `>= 90%` model-scoped cap appends a concise warning suffix (`· <Model> <rem>%`). Duplicate-UUID accounts display a `"Shared login"` pill and `"Shared Anthropic login detected"` inspector callout. | `src/desktop/accounts.rs`, `src/crew.rs` |

### 2.2 `parse_claude` Schema & Precision Contract (`src/quota.rs`)

Anthropic's OAuth usage endpoint (`GET https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1`, which also returns read-only `cedar_ember` reset credits) and Claude Code's native `get_usage` / `cachedUsageUtilization` payloads surface rate limits in two shapes:

1. **Legacy keyed objects** under `rate_limits`:
   - `five_hour` → key `"five-hour"`, label `"5-hour · All models"`
   - `seven_day` → key `"weekly"`, label `"Weekly · All models"`
   - `seven_day_oauth_apps` → key `"weekly-oauth"`, label `"Weekly · OAuth apps"`
   - `seven_day_opus` → key `"weekly-opus"`, label `"Weekly · Opus"`
   - `seven_day_sonnet` → key `"weekly-sonnet"`, label `"Weekly · Sonnet"`
   - `model_scoped[]` → key `"weekly-model-{i}"`, label `"Weekly · {display_name}"`
2. **Unified `limits[]` array** under `rate_limits.limits`:
   - `kind == "five_hour"` → key `"five-hour"`, label `"5-hour · All models"`
   - `kind == "weekly_all"` → key `"weekly"`, label `"Weekly · All models"`
   - `kind == "weekly_scoped"` → reuses existing `key` when a window with label `"Weekly · {scope.model.display_name}"` already exists, otherwise allocates the next unused `"weekly-model-{n}"` key.

**Precision precedence & deduplication rules (`claude_pct`, `upsert_claude_window`):**
- For legacy objects and `model_scoped[]`, `claude_pct(v, "utilization_precise", "utilization")` reads `utilization_precise` first and falls back to `utilization` only when `utilization_precise` is absent or `null`.
- For `limits[]` entries, `parse_claude` reads `claude_pct(row, "percent_precise", "percent")`, falling back to `claude_pct(row, "utilization_precise", "utilization")` only when `percent_precise` and `percent` are both absent/`null`.
- **Fail-closed precise validation:** If a non-null `precise_key` is present but non-numeric, non-finite, or outside `0.0..=100.0`, `claude_pct` immediately returns `Err("Invalid quota percentage.")` rather than silently falling back to the coarse key or clamping.
- When both legacy fields and `limits[]` exist in the same payload, `upsert_claude_window` deduplicates by `w.key == key || w.label == name`, upgrading coarse readings in place when a precise reading arrives and filling in a missing `resets_at_ms`.
- `extra_usage` is parsed optionally from `rate_limits.extra_usage` (`is_enabled`, `used_credits`, `monthly_limit`, `utilization_pct` via `claude_pct(extra, "utilization_precise", "utilization")`) and remains strictly read-only.
- `rate_limits_available != true` or zero parsed windows always returns `Err` (never fabricates available capacity).

### 2.3 `attach_observed_time` Reset-Jitter Tolerance (`src/quota/native_claude.rs`)

Native Claude CLI's `get_usage` control response omits the server observation timestamp, so Trogdor cross-checks it against the profile's `.claude.json` (`cachedUsageUtilization`) after the 300 ms `end_session` drain and `kill_process_tree`.

Anthropic's live API response and Claude Code's cached serialization can differ by small reset-timestamp jitter (e.g., sub-second / few-second serialization drift in `resets_at`) or integer vs. fractional utilization (`82` vs. `82.3`). Requiring byte-exact `saved.resets_at_ms == window.resets_at_ms` causes false confirmation failures on healthy live probes, leaving valid accounts stuck `unconfirmed = true` and ineligible for failover.

**Window matching contract in `attach_observed_time`:**
- **Identity & path gate (strict, never relaxed):** `cached()` resolves `claude_state_path(concrete, native)`, enforces `profiles::reject_symlink_ancestors(&path, "Claude state file")`, reads bounded to `MAX_STATE_JSON_BYTES` (`2 * 1024 * 1024` = 2 MiB), and verifies:
  - `oauthAccount.accountUuid` is non-empty,
  - `cachedUsageUtilization.accountUuid == oauthAccount.accountUuid`,
  - `fetchedAtMs > 0 && fetchedAtMs <= now` (rejects zero, negative, and future timestamps),
  - `claude_state_path(concrete, native)` reads `$HOME/.claude.json` only when `native == true` and `concrete` leaf is `.claude`; isolated profiles never cross into parent `$HOME`.
- **Window equivalence (bounded jitter tolerance):** every window in `probe.windows` matches a window in `snapshot.windows` with:
  - identical `label`,
  - `(saved.used_pct - window.used_pct).abs() <= WINDOW_PCT_MATCH_TOLERANCE` (`0.6`),
  - `resets_match_with_jitter(saved.resets_at_ms, window.resets_at_ms)`: `(None, None)` or `(Some(x), Some(y))` with `x.abs_diff(y) <= RESET_JITTER_TOLERANCE_MS` (`5_000` ms).
- **Confirmation gate (strict, never relaxed):**
  - On match, set `probe.observed_at_ms = Some(observed)`.
  - Promote `probe.unconfirmed = false` **only** when:
    ```text
    observed <= now
    && observed >= probe_started_ms.saturating_sub(FRESH_NATIVE_CONFIRM_WINDOW_MS)
    && now.saturating_sub(observed) <= FRESH_NATIVE_CONFIRM_WINDOW_MS
    ```
    where `FRESH_NATIVE_CONFIRM_WINDOW_MS == 120_000` ms.
  - Stale cache entries (`> 120s` old) retain their historical `observed_at_ms` for display but keep `probe.unconfirmed = true` so stale persisted data after a failed API read can never authorize routing.

### 2.4 Zero-Secret Identity Extraction & Duplicate-Identity Failover Guard

Two local Claude profiles (e.g., native `~/.claude` and a Crew-managed `.claude-work` directory, or two standalone profiles logged into the same Anthropic login) can occupy distinct canonical directories (`root` / `config_root`) while sharing one Anthropic billing/rate-limit pool (`oauthAccount.accountUuid`).

**Extraction contract (`src/quota.rs`, `src/quota/native_claude.rs`, `src/crew.rs`):**
- Public entry point: `quota::claude_account_identity` (re-exporting `native_claude::read_account_identity(concrete: &Path, native: bool) -> Option<ClaudeAccountIdentity>`).
- Resolves `.claude.json` via `claude_state_path(concrete, native)`, rejects symlink ancestors via `profiles::reject_symlink_ancestors`, and reads bounded to `MAX_STATE_JSON_BYTES` (`2 MiB`) via `quota::http::file_bounded`.
- Extracts only three zero-secret fields into `ClaudeAccountIdentity`, each sanitized by `clean_identity_field` (dropping `is_unsafe_quota_char` control and Unicode bidi characters, trimmed, byte-capped):
  - `account_uuid: String` — from `oauthAccount.accountUuid`, max **`80` bytes** (required, non-empty).
  - `org_name: Option<String>` — from `oauthAccount.organizationName`, max **`120` bytes**.
  - `display_name: Option<String>` — from `oauthAccount.displayName`, max **`80` bytes**.
- **Never** reads, logs, persists, or forwards OAuth access tokens, refresh tokens, or OS Keychain entries during identity extraction.
- `crew::Account` stores:
  - `account_uuid: Option<String>`
  - `account_org: Option<String>`
  - `duplicate_identity_of: Vec<String>` (deterministically sorted, deduplicated sibling labels/keys, capped at `MAX_DUPLICATE_IDENTITY_REFS = 16`, populated by `mark_duplicate_claude_identities` for both Crew and standalone private snapshots).

**Failover exclusion & cached UUID resolution (`src/handoff.rs`):**
- `handoff::CandidateAccount` remains backwards-compatible (no breaking struct fields added). Instead, `src/handoff.rs` resolves Claude profile UUIDs via a bounded mtime-keyed cache:
  - `CLAUDE_UUID_CACHE`: `OnceLock<Mutex<HashMap<PathBuf, (Option<SystemTime>, Option<String>)>>>`, bounded at `MAX_CLAUDE_UUID_CACHE_ENTRIES = 256` (clears on overflow; evicts entries when the file disappears or becomes non-regular; parses `.claude.json` outside the mutex).
  - Native root anchoring: `is_native_claude_root` anchors native `~/.claude` strictly against `shim::os_home_dir()` and checks `profiles::reject_symlink_ancestors` so arbitrary directories named `.claude` cannot read their parent's `.claude.json`.
  - Public helper: `handoff::accounts_share_claude_identity(root_a: &Path, root_b: &Path) -> bool`.
  - Batch pre-resolution: `resolve_candidate_claude_uuids(candidates)` resolves UUIDs once in $O(N)$ per evaluation cycle (eliminating $O(N^2)$ UI-thread `.claude.json` reads).
- Identity-collision exclusion is enforced in all four failover paths:
  1. `recommend_destination` / `recommend_destination_with_uuids`: filters out any Claude candidate matching `source_claude_uuid` (in addition to `account_key` and canonical `source_config_root`).
  2. `is_covered_by_system_default`: a depleted source is **not** covered if the active Claude system default in `active-defaults.json` shares `source_claude_uuid`.
  3. `has_same_harness_needing_refresh`: does not suggest refreshing a stale Claude sibling that shares `source_claude_uuid`.
  4. `confirmed_exhausted_count_with_uuids` (and test wrapper `confirmed_exhausted_count`): deduplicates exhausted accounts using `ExhaustedIdentity::ClaudeUuid(uuid)` for Claude profiles with a resolved UUID and `ExhaustedIdentity::Root(canonical_root_key)` otherwise, so two aliases of one exhausted account cannot falsely satisfy `ExhaustionRule::MaxAccounts(2)`.

### 2.5 Active / System Default vs. Standby & Primary-Window UI Semantics (`src/desktop/accounts.rs`)

Account cards and detail views keep three orthogonal dimensions visually distinct:

1. **Routing Role (where new launches go):**
   - `System default`: profile matches `active-defaults.json` for its `ShimTool` (`is_system_default_account`), deduplicated across Crew and private inventories so at most one card carries `System default` per provider.
   - `Next default`: queued in `pending_drains` (`DrainState`).
   - `Active` vs. `Standby`: `tile_badge_label(state, is_active_role)` distinguishes active routing/session role from standby slots without letting stale Crew `acc.active` override an explicit system default.
2. **Quota Freshness (`QuotaDisplayState`, honoring `INV-STANDBY-01`):**
   - `Fresh(peak)` → `"Exhausted"` (`>= 100%`), `"Low quota"` (`>= 70%`), or `"Active"` / `"Standby"` (`< 70%`). Only `Fresh` readings can authorize automatic routing.
   - `Standby(peak)` → `"Standby"` (`quota_status == "standby_daily"`, confirmed, and no primary window reset elapsed; display-only, cannot auto-route without a fresh check).
   - `Stale(peak)` → `"Last known"` (elapsed reset or expired TTL; muted bar).
   - `Unconfirmed` → `"Unavailable"` (no verified reading).
3. **Primary-Window vs. Model-Scoped Capacity & Duplicate-Identity Copy:**
   - `primary_quota_limits` / `is_model_scoped_window` separates account-wide windows (`5-hour · All models`, `Weekly · All models`, `Weekly · OAuth apps`) from model-scoped weekly caps (`Weekly · Fable`, `Weekly · Opus`, `Weekly · Sonnet`). General windows drive headline remaining `%`, `classify_quota`, and `quota_reset_summary`; model-scoped windows are shown individually in `Detail::Limits`.
   - When general `All models` capacity is `< 100%` used and any model-scoped weekly window is **`>= 90%` used**, `model_scoped_warning_suffix` appends `· <Model> <rem>%` to `quota_summary` (e.g., `29.0% remaining · Fable 0%`) so tight model caps stay visible without falsely marking the whole account `Exhausted`.
   - When `account.duplicate_identity_of` is non-empty, tiles and Maestro cards render a **`"Shared login"`** pill (with tooltip listing sibling profiles and optional `account_org`), and the account detail inspector displays a **`"Shared Anthropic login detected"`** callout explaining that both profiles draw from one quota pool and Trogdor will not fail over between them.

---

## 3. Maestro Compatibility Mode & Seamless Between-Turns Switching (`INV-MAESTRO-01..07`)

### 3.1 Module Ownership Boundary

| Module | Owned Responsibilities & Public Symbols |
| --- | --- |
| **`src/shim.rs`** | Hot-path routing & turn telemetry store: `MAESTRO_ROUTES_VERSION`, `MAX_MAESTRO_ROUTES_BYTES` (256 KiB), `MAX_MAESTRO_AGENT_ROUTES` (512), `MAX_MAESTRO_TURN_BYTES` (16 KiB); `MaestroAgentRoutes` (`agents`, `auto_switch_opt_out`), `MaestroAgentRoute`, `MaestroTurnRecord`; `validate_maestro_agent_id`, `is_unsafe_shim_char`; `read_maestro_agent_routes`, `set_maestro_agent_route`, `set_maestro_agent_route_returning_prior`, `set_maestro_agent_auto_switch`, `clear_maestro_agent_route`; `record_maestro_turn`, `record_maestro_turn_for_env`, `read_maestro_turn_record`, `read_maestro_turn_records`; `is_pid_alive`, `is_turn_pid_alive`; single-read hot-path `build_shim_command_with_attribution` / `exec_shim`. |
| **`src/maestro.rs`** | Maestro shim wiring (`detect_maestro_shim_status`, `enable_maestro_shims`, `disable_maestro_shims`, `maestro_tool_type`, `shim_tool_from_maestro_type`), read-only fleet discovery (`collect_maestro_fleet`, `collect_maestro_fleet_with_cli`, `MaestroFleetSnapshot`, `MaestroAgentInfo`, `MaestroAgentStats`, `MaestroRouteSource`), between-turns switch execution (`PendingMaestroSwitch`, `PendingMaestroSwitchKind`, `MaestroSwitchOutcome`, `execute_maestro_agent_switch`, `execute_maestro_agent_switch_with_cli`), and bounded audit history (`MaestroSwitchHistoryEntry`, `read_maestro_switch_history`, `append_maestro_switch_history`). |
| **`src/cli.rs`** | CLI surface under `trogdor shims maestro`: `MaestroShimsAction::{Status, Enable, Disable, Agents, ClearRoute}`. |
| **`src/desktop/maestro_view.rs` & `src/desktop/main.rs`** | Top-level `Page::Maestro` fleet view (`Agents`, `Provider Shims`, `Switch History` sub-tabs), 2-step cross-provider manual confirmation, fail-closed auto-switch evaluator, and `maestro_failed_switches` no-auto-replay guard. |

### 3.2 Invariant Registry

| ID | Invariant | Enforcement Point |
| --- | --- | --- |
| **`INV-MAESTRO-01`** | **Per-Agent Route Precedence & Fail-Open Safety.** When `MAESTRO_CALLER_AGENT_ID` is present and passes `validate_maestro_agent_id`, `trogdor shim <tool>` resolves `<data_dir>/maestro-agent-routes.json` before `active-defaults.json`. Every loaded route must pass `shim::validate_tool_default` (`INV-SHIM-01`, `INV-SHIM-02`) and match `route.tool == tool`. Missing, unreadable, corrupt, or invalid route entries fail open to `active-defaults.json` or native CLI without blocking turn execution. | `src/shim.rs::build_shim_command_with_attribution`, `src/shim.rs::resolve_valid_maestro_route` |
| **`INV-MAESTRO-02`** | **Zero-Pollution Hot Path & Pre-`exec` PID Telemetry.** On Unix, when `MAESTRO_CALLER_AGENT_ID` is valid, `exec_shim` performs a single route/attribution read and atomically writes `<data_dir>/maestro-turns/<agent-id>.json` (dir `0700`, file `0600`, 16 KiB cap) recording `std::process::id()` **before** `CommandExt::exec()` replaces the process image with the real provider CLI. The hot path never opens SQLite and never invokes `maestro-cli`. On nominal non-rollover turns it emits **zero bytes to stdout** (byte-identical to direct provider execution); on cross-account session rollover turns it either emits a single structured `maestro_session_rollover` v1 JSON control frame (Option 1: `NativeHandshake` when `MAESTRO_SESSION_ROLLOVER=1`) or runs an unbuffered line-by-line streaming JSON proxy rewriting session/conversation IDs in-place (Option 2: `ShimAliasingFallback` on stock Maestro). | `src/shim.rs::exec_shim`, `src/shim.rs::record_maestro_turn` |
| **`INV-MAESTRO-03`** | **In-Process Liveness Verification (No Process Spawning).** Turn liveness is determined in-process by reading `<data_dir>/maestro-turns/<agent-id>.json` (`read_maestro_turn_record`) and running `is_turn_pid_alive` / `is_pid_alive`. On macOS, `libc::proc_pidinfo(PROC_PIDTBSDINFO)` rejects zombies (`SZOMB`), foreign UIDs (`pbi_uid != geteuid()`), and recycled PIDs whose process start time exceeds `turn_started_at_ms + 5_000 ms`. On Linux, `libc::kill(pid, 0) == 0` (treating `EPERM` as not-our-turn `false`) is paired with `/proc/<pid>/stat` rejecting `'Z' | 'X' | 'x'` zombies. Trogdor never spawns `ps`, `pgrep`, or `lsof`, and never sends any signal other than `0` to a provider turn PID. | `src/shim.rs::is_turn_pid_alive`, `src/shim.rs::is_pid_alive` |
| **`INV-MAESTRO-04`** | **Strictly Read-Only Fleet Discovery & `maestro-sessions.json` Immutability.** Fleet discovery reads only: (a) `maestro-cli list agents --json` & `maestro-cli session list --json` (4 s timeout, 8 MiB stdout cap, scrubbed env, Unix `process_group(0)` reap), (b) when `maestro-cli` is offline/unavailable, a bounded read-only streaming fallback of `maestro-sessions.json` (`MAX_MAESTRO_SESSIONS_BYTES = 64 MiB`, `reject_symlink_ancestors`, never writing or rewriting it), (c) Maestro's `stats.db` via `crate::crew::connect` (private DB+WAL copy, `SQLITE_OPEN_READ_ONLY`, `PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;`, `LIMIT 2000`), and (d) `maestro-groups.json` (`MAX_MAESTRO_GROUPS_BYTES = 256 KiB`). Trogdor **never** mutates `maestro-sessions.json` or `maestro-settings.json`. | `src/maestro.rs::collect_maestro_fleet_with_cli`, `src/maestro.rs::read_maestro_sessions_fallback`, `src/maestro.rs::read_maestro_stats_db`, `src/maestro.rs::read_maestro_groups` |
| **`INV-MAESTRO-05`** | **Zero-Dropped-Transaction Between-Turns Gate.** Neither same-provider route switches nor cross-provider conversions ever interrupt, signal, restart, or mutate an in-flight turn. `execute_maestro_agent_switch_with_cli` checks BOTH caller `agent_is_busy` AND direct `shim::read_maestro_turn_record` + `shim::is_turn_pid_alive`, returning `MaestroSwitchOutcome::DeferredBusy` if busy; cross-provider switches additionally perform a fresh fail-closed `fetch_live_maestro_sessions(cli)` check right before mutation. When `session list` fails during discovery, `session_state_unconfirmed = true` marks all agents `busy = true` fail-closed. | `src/maestro.rs::execute_maestro_agent_switch_with_cli`, `src/maestro.rs::discover_via_maestro_cli` |
| **`INV-MAESTRO-06`** | **Atomic Cross-Provider Pre-Write, Conversion & Checked Rollback.** Cross-provider switches execute in strict order while verified idle: (1) atomically pre-write destination route & capture prior route inside the exclusive lock (`shim::set_maestro_agent_route_returning_prior`, preserving `auto_switch`), (2) invoke `maestro-cli update-agent <id> --provider <target> [--convert --accept-translation-limitations] --json` with explicit argv, scrubbed env, `process_group(0)` reap, 30 s timeout, and 256 KiB stdout cap, (3) strictly validate exit `0` and JSON object (no `success: false` or non-empty `error`), (4) on any error, atomically restore the prior route (or clear if none existed), surface any rollback failure with `trogdor shims maestro clear-route <id>`, and log a secret-scrubbed failure record. Failed switches are recorded in `maestro_failed_switches` and **never** auto-replayed. | `src/maestro.rs::execute_maestro_agent_switch_with_cli`, `src/shim.rs::set_maestro_agent_route_returning_prior`, `src/desktop/main.rs` |
| **`INV-MAESTRO-07`** | **Durable Switch Audit Trail & Boundary Containment.** Every switch outcome appends a secret-scrubbed, bidi/control-sanitized `MaestroSwitchHistoryEntry` to `<data_dir>/maestro-switch-history.json` (mode `0600`, exclusive lock with `O_NOFOLLOW | O_NONBLOCK`, atomic temp+`rename`, max `200` entries and `512 KiB` with oldest-entry byte-cap eviction loop). All agent IDs used in filenames, route maps, or CLI arguments must satisfy `shim::validate_maestro_agent_id` (`^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$`, rejecting leading `-`, `.`, `/`, `\`, `..`, NUL, and control/bidi chars). | `src/maestro.rs::append_maestro_switch_history`, `src/maestro.rs::scrub_secrets`, `src/shim.rs::validate_maestro_agent_id` |

### 3.3 Per-Agent Routing (`maestro-agent-routes.json`, owned by `src/shim.rs`)

**File location, bounds & locking:**
- Path: `<data_dir>/maestro-agent-routes.json` (mode `0600`, inside `0700` `data_dir`).
- Lock: `<data_dir>/maestro-agent-routes.lock` (mode `0600`, opened with `O_NOFOLLOW | O_NONBLOCK` on Unix, exclusive `fs2::FileExt::lock_exclusive()`).
- Caps: `MAX_MAESTRO_ROUTES_BYTES = 256 * 1024` (256 KiB), `MAX_MAESTRO_AGENT_ROUTES = 512` (enforced on both `agents` and `auto_switch_opt_out`).
- Fail-closed mutation: `clear_maestro_agent_route` fails closed if `maestro-agent-routes.json` is corrupt or unreadable rather than wiping unrelated agents. `set_maestro_agent_auto_switch` persists opt-outs in `auto_switch_opt_out` without artificially pinning `ProviderDefault` or `NativeProfile` agents.
- Persistence: `profiles::write_private_new` (`create_new(true)`, `0600`, `sync_all()`), symlink re-check, atomic `fs::rename`, cleanup temp on error.

**Schema (`MaestroAgentRoutes` & `MaestroAgentRoute`, `#[serde(deny_unknown_fields)]`):**
```json
{
  "version": 1,
  "updated_at_ms": 1796362626000,
  "agents": {
    "agent-abc123": {
      "agent_id": "agent-abc123",
      "tool": "claude",
      "target": {
        "account_key": "crew:claude:work",
        "label": "Claude Work",
        "env_home": "/Users/alice/.claude-work",
        "config_root": "/Users/alice/.claude-work",
        "set_at_ms": 1796362626000
      },
      "auto_switch": true,
      "updated_at_ms": 1796362626000
    }
  },
  "auto_switch_opt_out": [
    "agent-manual-only"
  ]
}
```

**Agent ID validation (`src/shim.rs::validate_maestro_agent_id`):**
- Non-empty, `<= 128` bytes.
- First byte ASCII alphanumeric (`is_ascii_alphanumeric()`), blocking leading `-` CLI flag injection into `maestro-cli update-agent <id>` and hidden dotfiles.
- Remaining bytes strictly ASCII alphanumeric, `-`, or `_` (and `!id.contains("..")`), blocking path traversal `/`, `\`, `.`, NUL, shell metacharacters, and control/bidi characters.

**Hot-path resolution order in `shim::build_shim_command_with_attribution`:**
1. **Explicit bypass:** `TROGDOR_BYPASS_SHIM` or `TROGDOR_SHIM_BYPASS` truthy → execute `real_bin` unchanged.
2. **Caller explicit override:** `caller_explicit_override(tool, &real_home_canon, &get_env)` true (e.g., `TROGDOR_SHIM_PINNED_TOOL == tool.provider_key()`, or non-empty `CLAUDE_CONFIG_DIR` / `CODEX_HOME` / `AGY_CONFIG_DIR` / `GROK_HOME` / `GEMINI_CLI_HOME` / `GEMINI_CONFIG_DIR` / non-home `HOME`) → execute `real_bin` unchanged (while setting `TROGDOR_MAESTRO_AGENT_ID` when valid).
   - *Diagnostic:* `maestro::detect_maestro_shim_status` inspects `customEnvVars` in `maestro-agent-configs.json` (`env_bypass_vars`, storing key names only, never values) and surfaces a warning in the Maestro view and CLI if Maestro injects a bypass variable.
3. **Per-agent Maestro route (highest routing precedence):**
   - Read `MAESTRO_CALLER_AGENT_ID` from env and validate via `validate_maestro_agent_id`.
   - Look up `agents.get(agent_id)` in `<data_dir>/maestro-agent-routes.json` lock-free (bounded to 256 KiB, no symlinks).
   - If an entry exists **and** `route.tool == tool` **and** `validate_tool_default(data_dir, home, tool, &route.target)` succeeds:
     - Apply `configure_profile_environment`, set `TROGDOR_SHIM_PINNED_TOOL` and `TROGDOR_SHIM_ACCOUNT`, and return attribution in a single read (no double-read in `exec_shim`).
   - If missing, corrupt, invalid, or `route.tool != tool` → **fail open** to step 4 (`active-defaults.json`) or step 5 (native) without blocking the turn or writing to stdout.
4. **System-wide default:** read `<data_dir>/active-defaults.json`, validate via `validate_tool_default`, apply `configure_profile_environment`.
5. **Native fallback:** pass straight through to `real_bin` with native profile attribution.

### 3.4 Hot-Path Turn Telemetry (`maestro-turns/<agent-id>.json`, owned by `src/shim.rs`)

Because `trogdor shim <tool>` calls Unix `CommandExt::exec()`, the shim process *becomes* the provider process with the exact same OS PID (`std::process::id()`). Writing a bounded turn record immediately before `exec()` gives Trogdor exact, lock-free turn-start visibility without polling external commands or touching SQLite.

**File layout & write contract (`record_maestro_turn`):**
- Directory: `<data_dir>/maestro-turns/` (mode `0700`, symlink ancestors rejected, capped at `MAX_MAESTRO_AGENT_ROUTES = 512` files).
- File: `<data_dir>/maestro-turns/<agent-id>.json` (mode `0600`, `MAX_MAESTRO_TURN_BYTES = 16 * 1024` = 16 KiB).
- Atomic write: reads prior `turn_count` (incrementing saturatingly), writes `.turn.<pid>.<uuid>.tmp` via `profiles::write_private_new` (`0600`), verifies destination is not a symlink, atomically `fs::rename`s over `<agent-id>.json`.
- **Schema (`MaestroTurnRecord`, `#[serde(deny_unknown_fields)]`):**
  ```json
  {
    "agent_id": "agent-abc123",
    "tab_id": "tab-1",
    "query_source": "user",
    "tool": "claude",
    "account_key": "crew:claude:work",
    "account_label": "Claude Work",
    "config_root": "/Users/alice/.claude-work",
    "pid": 48291,
    "turn_started_at_ms": 1796362626123,
    "turn_count": 4
  }
  ```
  - Optional metadata fields (`tab_id` from `MAESTRO_CALLER_TAB_ID`, `query_source` from `MAESTRO_QUERY_SOURCE`, `account_label`, `account_key`) are stripped of `is_unsafe_shim_char` control/bidi characters and length-capped (`128`, `64`, `120`, `160` chars respectively).
- **Failure handling on the hot path:** if writing telemetry fails, `exec_shim` ignores the error (`let _ = record_maestro_turn(...)`), **never aborts the turn**, and **never writes to stdout**.

**In-process liveness check (`read_maestro_turn_record` + `is_turn_pid_alive`):**
1. Direct lookup (`read_maestro_turn_record(data_dir, agent_id)`) validates `agent_id`, rejects symlink ancestors, checks `!is_link && is_file && len <= 16 KiB`, parses `MaestroTurnRecord`, and verifies `rec.agent_id == agent_id` (no directory-scan cap can hide a live turn).
2. `is_turn_pid_alive(&rec)`:
   - Rejects `pid <= 1` (never probes `0`, `1`, or negative PIDs).
   - **macOS:** queries `libc::proc_pidinfo(pid, PROC_PIDTBSDINFO, ...)` in-process; rejects zombies (`pbi_status == SZOMB`), foreign UIDs (`pbi_uid != geteuid()`), and recycled PIDs where process start time `start_ms > record.turn_started_at_ms.saturating_add(5_000)`.
   - **Linux:** calls `libc::kill(pid, 0) == 0` (rejecting `EPERM` / foreign UIDs) and reads `/proc/<pid>/stat` to reject `'Z' | 'X' | 'x'` zombie/dead states.
   - **Other Unix:** `libc::kill(pid, 0) == 0`.

### 3.5 Read-Only Fleet Discovery (`src/maestro.rs`)

`collect_maestro_fleet` / `collect_maestro_fleet_with_cli` aggregates strictly read-only sources under bounded timeouts, scrubbed subprocess environments (`env_clear()` + minimal Unix allowlist + sanitized absolute `PATH`), Unix `process_group(0)` + `ChildProcessGuard` reaping, and size caps:

| Source | Access Mechanism | Purpose | Hard Boundaries |
| --- | --- | --- | --- |
| `maestro-cli list agents --json` | Bundled `/Applications/Maestro.app/Contents/Resources/maestro-cli.js` via Node (`TROGDOR_MAESTRO_CLI_PATH` strictly `#[cfg(test)]`), explicit argv, scrubbed env, **`4 s`** timeout (`MAESTRO_FLEET_CLI_TIMEOUT`), **`8 MiB`** stdout cap (`MAX_MAESTRO_DISCOVERY_OUTPUT_BYTES`), 16 KiB stderr cap, `Stdio::null()` stdin | Authoritative agent IDs, names, provider (`claude-code`, `codex`, `antigravity`, `grok`, `gemini-cli`), `cwd`, group ID, bookmark, SSH remote flag | Capped at `MAX_MAESTRO_AGENT_ROUTES = 512` valid IDs; if offline/unavailable, falls back to read-only `maestro-sessions.json` |
| `maestro-cli session list --json` | Same bounded CLI runner (**`4 s`** timeout, **`8 MiB`** stdout cap) | Live session busy state (`busy`, `running`, `streaming`, `working`, `thinking`, `in_progress`, `active`), open tab count, active tab title, last activity timestamp | **Fail-closed:** if `list agents` succeeds but `session list` fails, `session_state_unconfirmed = true` marks every discovered agent `busy = true` |
| `<maestro_dir>/maestro-sessions.json` *(offline fallback only)* | Strictly read-only streaming `BufReader::new(file.take(MAX_MAESTRO_SESSIONS_BYTES))` (**`64 MiB`** cap), `reject_symlink_ancestors`, `!is_link && is_file` | Discover configured agents, fallback busy state, last activity, and fallback usage stats when `maestro-cli` is absent or Maestro is offline | **Read-only only** — ignores `aiLogs` transcripts, caps at 512 agents, and **never** opens for write or mutates `maestro-sessions.json` |
| `<maestro_dir>/stats.db` | Reuses `crate::crew::connect(&path)` (private temp copy of DB + optional `-wal`, `SQLITE_OPEN_READ_ONLY \| SQLITE_OPEN_NO_MUTEX`, `PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;`) | Aggregated `query_events` turn counts (total, 24h, user, auto), tokens, cost, average duration, and `last_turn_at_ms` | Never opens live `stats.db` directly (prevents `-shm` creation in Maestro's dir); `LIMIT 2000`; rejects symlinks & active rollback journals |
| `<maestro_dir>/maestro-groups.json` | Bounded regular-file read (**`MAX_MAESTRO_GROUPS_BYTES = 256 KiB`**), `reject_symlink_ancestors`, `!is_link && is_file` | Agent group names & emoji labels in `maestro_view.rs` | Non-fatal when missing or malformed (emits warning) |

**Explicitly forbidden writes:**
- **`maestro-sessions.json`:** NEVER opened for write and never rewritten by Trogdor (only streamed read-only as an offline fallback when `maestro-cli` is unavailable).
- **`maestro-settings.json`:** NEVER opened or mutated by Trogdor.
- **`maestro-agent-configs.json`:** Mutated ONLY by `enable_maestro_shims` / `disable_maestro_shims` (bounded by `MAX_MAESTRO_CONFIG_BYTES = 1 MiB`, limited strictly to `configs[<toolType>].customPath`, backed up under `maestro-backups/` with mode `0600`).

### 3.6 Between-Turns Switching State Machine (`src/maestro.rs`, `src/desktop/main.rs`)

```mermaid
stateDiagram-v2
  [*] --> Idle : Agent discovered, turn PID dead & session idle
  [*] --> InFlight : Turn PID alive, Maestro busy, or session_state_unconfirmed

  Idle --> InFlight : Shim writes maestro-turns/<id>.json (new turn starts)
  InFlight --> Idle : Turn PID exits & Maestro session idle

  Idle --> Applied : Same-provider -> set_maestro_agent_route_returning_prior + history
  InFlight --> Queued : Switch queued in maestro_pending_switches (DeferredBusy)
  Queued --> Applied : Agent Idle -> execute_maestro_agent_switch OK -> history
  Queued --> Idle : Cancelled by user / agent remote

  Idle --> CrossConverting : Confirmed cross-provider -> live session check -> pre-write route -> update-agent
  Queued --> CrossConverting : Agent Idle -> live session check -> pre-write route -> update-agent
  CrossConverting --> Queued : Fresh live session check busy/unconfirmed (DeferredBusy)
  CrossConverting --> Applied : update-agent exit 0 + valid JSON -> history
  CrossConverting --> FailedRolledBack : update-agent error/timeout -> restore prior route -> history + maestro_failed_switches

  Applied --> Idle : Ready for next turn on new account/provider
  FailedRolledBack --> Idle : Error preserved in maestro_error; no automatic replay
```

#### Core Types (`src/maestro.rs`)
- `PendingMaestroSwitch { agent_id, agent_name, from_tool, from_account_label, kind, reason, queued_at_ms, auto_triggered }`
- `PendingMaestroSwitchKind`:
  - `SameProviderAccount { target: shim::ToolDefault }`
  - `CrossProvider { target_tool: ShimTool, target_account: shim::ToolDefault, convert_context: bool }`
- `MaestroSwitchOutcome`:
  - `Applied { summary: String, cross_provider: bool }`
  - `DeferredBusy { reason: String }`

#### Detailed Execution Protocols (`execute_maestro_agent_switch_with_cli`)

**Hard pre-flight gate (both kinds):**
1. Validate `switch.agent_id` via `shim::validate_maestro_agent_id`.
2. Direct liveness probe: `shim::read_maestro_turn_record(data_dir, &switch.agent_id).filter(shim::is_turn_pid_alive)`.
3. If `agent_is_busy || live_pid.is_some()` → return `Ok(MaestroSwitchOutcome::DeferredBusy { reason })` without mutating any file.

**1. Same-Provider Switch (`PendingMaestroSwitchKind::SameProviderAccount`):**
1. Atomically write route via `shim::set_maestro_agent_route_returning_prior(..., auto_switch: None, now_ms)` (preserves existing `auto_switch` / `auto_switch_opt_out`, validates `ToolDefault` under `INV-SHIM-01/02`).
2. Append `MaestroSwitchHistoryEntry { success: true, cross_provider: false, ... }` to `maestro-switch-history.json`.
3. Return `Ok(MaestroSwitchOutcome::Applied { summary, cross_provider: false })`.

**2. Cross-Provider Switch (`PendingMaestroSwitchKind::CrossProvider`):**
1. **Desktop confirmation & guardrails (`src/desktop/maestro_view.rs`, `src/desktop/main.rs`):**
   - Manual cross-provider switches use a **2-step confirmation** in the Maestro switch drawer (requiring explicit confirmation and verifying the target provider is shimmed before executing `--convert`).
   - Automatic cross-provider switching honors `HandoffScope` and `rec.requires_confirmation` (never silently converts when confirmation is required), requires fresh verified quota within policy, and checks `maestro_failed_switches` so failed agents are never auto-replayed.
2. **Fresh live busy gate:** `execute_maestro_agent_switch_with_cli` runs `fetch_live_maestro_sessions(cli)` right before mutating Maestro's provider. If the agent is busy OR live session state cannot be confirmed, it returns `Ok(MaestroSwitchOutcome::DeferredBusy { .. })` (fail-closed).
3. **Atomic snapshot & pre-write:** `shim::set_maestro_agent_route_returning_prior(..., *target_tool, target_account, None, now_ms)` captures `prior_route` and pre-writes the destination route inside the exclusive lock so any turn Maestro fires immediately after conversion lands on the exact destination account. (Safe if an old-provider turn starts before conversion completes because the hot path checks `route.tool == tool`.)
4. **Invoke `maestro-cli`:**
   ```text
   maestro-cli update-agent <agent_id> \
     --provider <maestro_tool_type(target_tool)> \
     [--convert --accept-translation-limitations] \
     --json
   ```
   Executed via `build_maestro_cli_command` + `run_command_bounded` with scrubbed env, Unix `process_group(0)` + `ChildProcessGuard`, **`30 s`** timeout (`MAESTRO_UPDATE_CLI_TIMEOUT`), **`256 KiB`** stdout cap (`MAX_MAESTRO_UPDATE_OUTPUT_BYTES`), and `16 KiB` stderr cap.
5. **Strict JSON validation & checked rollback:**
   - Requires exit code `0`, valid JSON object on stdout, `success != false`, and no non-empty `error` field.
   - On any failure/timeout/invalid JSON: restores `prior_route` via `shim::set_maestro_agent_route` (preserving `prev.auto_switch`) or removes the route via `shim::clear_maestro_agent_route`. If rollback itself fails, appends `(rollback failed: ...; run \`trogdor shims maestro clear-route <agent_id>\` to recover)` to the sanitized, secret-scrubbed error detail.
   - Appends `MaestroSwitchHistoryEntry { success: false, cross_provider: true, ... }` and returns `Err(detail)`.
   - Desktop records the failure in `maestro_failed_switches` and preserves `maestro_error` (no auto-replay).

#### Audit History Schema (`maestro-switch-history.json`, owned by `src/maestro.rs`)
- Path: `<data_dir>/maestro-switch-history.json` (mode `0600`, lock `maestro-switch-history.lock` with `O_NOFOLLOW | O_NONBLOCK`).
- Bounds: `MAX_MAESTRO_SWITCH_HISTORY = 200` entries and `MAX_MAESTRO_SWITCH_HISTORY_BYTES = 512 * 1024` (512 KiB). `append_maestro_switch_history` trims excess count and then runs a byte-cap eviction loop (`entries.remove(0)`) until the encoded JSON is `<= 512 KiB`.
- Fields (`Vec<MaestroSwitchHistoryEntry>`):
  ```json
  [
    {
      "at_ms": 1796362626000,
      "agent_id": "agent-abc123",
      "agent_name": "Trogdor Core",
      "from_tool": "claude",
      "from_account": "Claude Backup",
      "to_tool": "codex",
      "to_account": "Codex Local",
      "cross_provider": true,
      "mode": "manual",
      "reason": "Manual cross-provider conversion to Codex (Codex Local).",
      "success": true,
      "detail": "Converted Trogdor Core from Claude (Claude Backup) to Codex (Codex Local) for next turn."
    }
  ]
  ```
  All strings pass `sanitize_single_line` (stripping control & bidi chars) and `reason` (max 240 chars) / `detail` (max 400 chars) pass `scrub_secrets` (`Bearer`, `sk-`, `gh*_`, `github_pat_`, `AKIA`, `xai-`, `AIza` tokens replaced with `[REDACTED]`).

### 3.7 CLI Subcommands (`src/cli.rs`)

All Maestro CLI operations live under `trogdor shims maestro` (`ShimsAction::Maestro { action: MaestroShimsAction }`):

| Command | Behavior |
| --- | --- |
| `trogdor shims maestro status [--json]` | Read-only check of `maestro-agent-configs.json` provider `customPath` wiring (`Connected`, `Not connected`, `Maestro not found`), `env_bypass_vars`, and bounded read-only rollover capability probe (`Rollover:` line / JSON `rollover_mode` and `rollover_label`). |
| `trogdor shims maestro enable` | Backs up `maestro-agent-configs.json` (`0600`) and pins all 5 supported providers (`antigravity`, `claude-code`, `codex`, `grok`, `gemini-cli`) to `~/.trogdor/shims/<binary>`. |
| `trogdor shims maestro disable` | Restores prior non-shim `customPath` values from `maestro-backups/` or removes Trogdor pins cleanly. |
| `trogdor shims maestro agents [--json]` | Runs read-only `collect_maestro_fleet` and reports discovered agents, live busy/PID status, route source (`pinned`, `default`, `native`, `unsupported`), bound account, and turn telemetry. |
| `trogdor shims maestro clear-route <agent_id>` | Calls `shim::clear_maestro_agent_route` to remove a per-agent route override (failing closed on corrupt route files) so the agent falls back to the provider default. |

### 3.8 Dual-Mode Seamless Session Rollover (`v0.1.10`, `src/maestro.rs`, `src/shim.rs`)

When a same-provider account switch occurs while Maestro still holds an open session ID from the previous profile, resuming that session ID directly on the new account would trigger a session-resume failure warning. Trogdor resolves this automatically across two modes:

1. **Option 1 — Native Handshake (`MAESTRO_SESSION_ROLLOVER=1`):** When the running Maestro instance advertises native rollover support via `MAESTRO_SESSION_ROLLOVER=1`, `src/shim.rs` strips the stale resume flag, injects a smart-compacted handoff context prompt, emits one `maestro_session_rollover` v1 JSON control frame on stdout, and direct-execs the provider CLI (Antigravity, Gemini, Codex, and headless `stream-json` Claude).
2. **Option 2 — Shim Aliasing Fallback (stock Maestro):** When `MAESTRO_SESSION_ROLLOVER=1` is absent, `src/shim.rs` maintains `<data_dir>/maestro-session-aliases.json` (mode `0600`, exclusive `fs2` lock, symlink-safe, LRU-capped) mapping Maestro's external session ID to the active profile's real session ID, and runs an unbuffered line-by-line streaming JSON proxy (4 MiB line cap, SIGTERM/SIGINT forwarding, field-scoped session/conversation ID rewriting) supporting A→B, subsequent turns, chained B→C, and bounce-back B→A/C→A with fail-closed `BrokenTarget` handling.
3. **Installed Capability Probe (`src/maestro.rs`):** `probe_maestro_rollover_support` scans the installed Maestro CLI script / sibling `trogdor-capabilities.json` read-only in bounded 64 KiB overlapping chunks (32 MiB cap, zero subprocesses, never opening `app.asar`) and surfaces the result in `trogdor shims maestro status [--json]` (`native_handshake`, `shim_aliasing_fallback`, or `unknown`).

---

## 4. Dependency Ordering (Disjoint Execution DAG)

Work decomposes into an acyclic DAG with disjoint file ownership so slices can be implemented, tested, and verified independently without merge clashes or circular imports.

```mermaid
flowchart TD
  S1["Slice 1: Claude Quota & Identity Core\nsrc/quota.rs, src/quota/native_claude.rs"]
  S2["Slice 2: Identity Propagation & Failover Guard\nsrc/crew.rs, src/handoff.rs"]
  S3["Slice 3: Per-Agent Shim Routing & Pre-exec Turn Telemetry\nsrc/shim.rs"]
  S4["Slice 4: Maestro Fleet Discovery, Switching & Audit\nsrc/maestro.rs"]
  S5["Slice 5: Maestro CLI Surface\nsrc/cli.rs"]
  S6["Slice 6: Accounts UI Badges, Primary-Window & Shared Login\nsrc/desktop/accounts.rs"]
  S7["Slice 7: Maestro Desktop View, 2-Step Confirm & App Wiring\nsrc/desktop/maestro_view.rs, src/desktop/views.rs, src/desktop/main.rs"]

  S1 --> S2
  S2 --> S6
  S3 --> S4
  S2 --> S4
  S4 --> S5
  S4 --> S7
  S6 --> S7
```

### Slice Contracts

| Slice | Files in Scope | Depends On | Core Contract & Verification Gate |
| --- | --- | --- | --- |
| **1. Claude Quota & Identity Core** | `src/quota.rs`, `src/quota/native_claude.rs` | — | `parse_claude` handles fail-closed `claude_pct` (`utilization_precise`/`percent_precise`) + `limits[]` (`five_hour`, `weekly_all`, `weekly_scoped`); `attach_observed_time` tolerates `RESET_JITTER_TOLERANCE_MS = 5_000` and `WINDOW_PCT_MATCH_TOLERANCE = 0.6` with strict UUID + `FRESH_NATIVE_CONFIRM_WINDOW_MS = 120_000` + `reject_symlink_ancestors`; zero-secret `quota::claude_account_identity` / `native_claude::read_account_identity` returning `ClaudeAccountIdentity { account_uuid (80B), org_name (120B), display_name (80B) }`. |
| **2. Identity Propagation & Failover Guard** | `src/crew.rs`, `src/handoff.rs` | Slice 1 | Populate `crew::Account.{account_uuid, account_org, duplicate_identity_of}`; add 256-entry mtime-keyed `CLAUDE_UUID_CACHE`, anchored `is_native_claude_root`, `accounts_share_claude_identity`, and $O(N)$ UUID exclusion in `recommend_destination`, `is_covered_by_system_default`, `has_same_harness_needing_refresh`, and `confirmed_exhausted_count_with_uuids`. |
| **3. Per-Agent Shim Routing & Telemetry** | `src/shim.rs` | — (parallel with Slices 1–2) | `MaestroAgentRoutes` (`agents` + `auto_switch_opt_out`), `MaestroAgentRoute`, `MaestroTurnRecord`, `validate_maestro_agent_id`, `read_maestro_turn_record`, `is_turn_pid_alive`, fail-closed `clear_maestro_agent_route`, atomic `set_maestro_agent_route_returning_prior`, single-read `exec_shim` route precedence + fail-open pre-`exec` `maestro-turns/<id>.json` (16 KiB cap) with zero stdout pollution. |
| **4. Maestro Fleet, Switching & Audit** | `src/maestro.rs` | Slices 2, 3 | Read-only fleet discovery (`maestro-cli` 4 s / 8 MiB + fail-closed `session_state_unconfirmed` + 64 MiB read-only `maestro-sessions.json` streaming fallback + `crew::connect` `stats.db` `LIMIT 2000` + `maestro-groups.json` 256 KiB); `PendingMaestroSwitch` / `MaestroSwitchOutcome` / `execute_maestro_agent_switch` (30 s / 256 KiB, strict JSON check, scrubbed env, `process_group(0)` reap, checked rollback); `maestro-switch-history.json` (512 KiB + 200 entry eviction loop). |
| **5. CLI Integration** | `src/cli.rs` | Slice 4 | `trogdor shims maestro {status, enable, disable, agents, clear-route <agent_id>}` reusing `src/maestro.rs` and `src/shim.rs`. |
| **6. Accounts UI Accuracy** | `src/desktop/accounts.rs` | Slice 2 | Deduplicated `System default` / `Next default` / `Active` vs `Standby`, primary-window `%` + `>= 90%` `model_scoped_warning_suffix`, `account_org`, and `"Shared login"` pill + `"Shared Anthropic login detected"` inspector callout. |
| **7. Maestro Desktop View & Wiring** | `src/desktop/maestro_view.rs`, `src/desktop/views.rs`, `src/desktop/main.rs` | Slices 4, 6 | Top-level `Page::Maestro` fleet view (`Agents`, `Provider Shims`, `Switch History`), bound-account live quota gauge, `"Shared login"` pill, inline switch drawer with 2-step cross-provider confirmation, fail-closed auto-switch honoring `requires_confirmation`, and `maestro_failed_switches` no-auto-replay guard. |

**Verification commands (required after each slice, using worktree-local `CARGO_HOME` and `TMPDIR`):**
```sh
st cargo fmt --check
st cargo test --locked --all-targets --features desktop
st cargo clippy --locked --all-targets --features desktop -- -D warnings
```

---

## 5. Failure-Cause Table & Recovery Paths (Pre-Mortem)

| # | Failure Mode / Trigger | Root Mechanism | Guard / Invariant | Recovery Path |
| --- | --- | --- | --- | --- |
| **F1** | **Anthropic `resets_at` or rounding jitter breaks confirmation** | `get_usage` returns `.000Z` / coarse `%` while `.claude.json` cached `.842Z` / precise `%`; strict equality leaves `unconfirmed = true` | `INV-CLAUDE-ID-01`: `RESET_JITTER_TOLERANCE_MS = 5_000` ms + `WINDOW_PCT_MATCH_TOLERANCE = 0.6`, keeping strict UUID match, `reject_symlink_ancestors`, and `120_000` ms freshness window | Live probe confirms cleanly; genuine stale cache (`> 120s`) or UUID mismatch still remains `unconfirmed = true`. |
| **F2** | **Duplicate-UUID failover loop ("false headroom")** | Native `~/.claude` and `.claude-work` have distinct `root` paths but same `oauthAccount.accountUuid`; exhausted account fails over to itself or double-counts `MaxAccounts(2)` | `INV-CLAUDE-ID-02`: `CLAUDE_UUID_CACHE` + `accounts_share_claude_identity` exclude identical `account_uuid` in `recommend_destination`, `is_covered_by_system_default`, `has_same_harness_needing_refresh`, and `confirmed_exhausted_count_with_uuids` | Failover skips the alias and selects a distinct UUID or reports unavailability; UI flags both cards with `"Shared login"`. |
| **F3** | **Corrupt, oversized, or symlinked `maestro-agent-routes.json`** | External edit, partial crash, or hostile symlink in `data_dir` | `INV-MAESTRO-01`, `INV-SHIM-01/02`: bounded read (`256 KiB`), `reject_symlink_ancestors`, `#[serde(deny_unknown_fields)]`, `validate_tool_default`; hot path fails open; `clear_maestro_agent_route` fails closed instead of wiping unrelated routes | Turn runs using `active-defaults.json` or native CLI; UI/CLI surfaces route error cleanly. |
| **F4** | **Stdout pollution breaks Maestro `stream-json` parsing** | Warning printed to stdout during shim route lookup or turn-telemetry write corrupts Maestro's NDJSON parser and drops the turn | `INV-MAESTRO-02`: single-read `exec_shim` never writes to stdout; `record_maestro_turn` errors are non-fatal and silent | Provider stdout stays byte-identical to direct execution. |
| **F5** | **Mid-turn switch kills or corrupts an in-flight agent turn** | User clicks switch (or auto-switch fires) while a turn is active, or `session list` fails during discovery | `INV-MAESTRO-05`: `agent_is_busy` (fail-closed `session_state_unconfirmed`) OR direct `read_maestro_turn_record` + `is_turn_pid_alive` OR fresh `fetch_live_maestro_sessions` forces `DeferredBusy` | Active turn finishes undisturbed on its pinned profile; switch commits strictly after turn exit. |
| **F6** | **Cross-provider `maestro-cli update-agent --convert` fails, hangs, or returns bad JSON** | Maestro rejects conversion, hangs, exits non-zero, or returns `{ "success": false }` after route pre-write | `INV-MAESTRO-06`: 30 s timeout, 256 KiB cap, scrubbed env, `process_group(0)` reap, strict JSON validation, atomic rollback to `prior_route`, secret-scrubbed audit log, `maestro_failed_switches` no-auto-replay guard | Agent stays on its previous provider & account; error preserved in `maestro_error` (with `trogdor shims maestro clear-route <id>` hint if rollback itself failed). |
| **F7** | **Crash / power loss between pre-write and `maestro-cli update-agent`** | Trogdor exits after writing target-tool route but before `update-agent` runs | `INV-MAESTRO-01` tool-match guard: shim checks `route.tool == tool`; mismatched target-tool route is ignored while agent remains on old provider | Old provider continues operating uninterrupted via `active-defaults.json` or native; `trogdor shims maestro clear-route <id>` or UI resets cleanly. |
| **F8** | **PID recycling or zombie process makes a dead turn look busy forever** | OS reuses a dead provider's PID or leaves a zombie `'Z'` entry | `INV-MAESTRO-03`: `is_turn_pid_alive` uses `proc_pidinfo(PROC_PIDTBSDINFO)` (rejecting `SZOMB`, foreign UID, and start time `> turn_started_at_ms + 5_000 ms`) on macOS, and `kill(pid, 0) == 0` + `/proc/<pid>/stat` (rejecting `'Z' \| 'X' \| 'x'`) on Linux | Stale/recycled turn file is treated as exited; switch unblocks cleanly. |
| **F9** | **`stats.db` SQLite contention or `-shm` pollution in Maestro's directory** | Opening Maestro's live `stats.db` directly causes SQLite to create `-shm` or contend with Maestro's WAL writer | `INV-MAESTRO-04`: `read_maestro_stats_db` reuses `crew::connect(&path)` (private DB+WAL copy, `SQLITE_OPEN_READ_ONLY`, `PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;`, `LIMIT 2000`) | Maestro's database directory is never touched for write; transient WAL mutation retries cleanly. |
| **F10** | **Maestro `customEnvVars` silently bypasses Trogdor shims** | User configured `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `AGY_CONFIG_DIR`, `GROK_HOME`, `GEMINI_CLI_HOME`, `GEMINI_CONFIG_DIR`, or `HOME` in `maestro-agent-configs.json` | `detect_maestro_shim_status` (`env_bypass_vars`) surfaced in Maestro `Provider Shims` tab & CLI diagnostics | Warning names only the conflicting env key (never its value) and instructs clearing it in Maestro settings. |
| **F11** | **SSH remote Maestro session targeted for local shim switch** | SSH sessions only honor remote binary / `sessions[].customPath`, not local `configs[<toolType>].customPath` | `INV-MAESTRO-04`: `MaestroAgentInfo.remote = true` marks SSH sessions non-routable (`REMOTE SSH`) | Switch controls disabled and pending switches purged for remote agents. |
| **F12** | **Malicious or malformed `MAESTRO_CALLER_AGENT_ID` (path traversal / flag injection)** | Untrusted env value like `../../etc/passwd` or `--provider` passed into `maestro-turns/<id>.json` or `maestro-cli update-agent <id>` | `INV-MAESTRO-07`: `shim::validate_maestro_agent_id` (`^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$`) enforced at shim ingress, file path construction, route maps, and CLI argv | Invalid IDs are ignored on the hot path (fail-open) and rejected with an error on control-plane mutations. |
| **F13** | **Wall-clock jump backwards during probe or switch** | NTP/sleep adjustment moves `now_ms` earlier than `fetchedAtMs` or `turn_started_at_ms` | `cached()` rejects `observed > now` (stays unconfirmed); switch coordinator uses `saturating_sub` and never deadlocks on negative deltas | Next fresh observation restores confirmation; queued switches still resolve on dead turn PID + idle session. |

---

## 6. Symptom Traps Rejected

1. **Clamping or ignoring `unconfirmed` on native Claude probes (or silently falling back on malformed `*_precise`):** Dropping `FRESH_NATIVE_CONFIRM_WINDOW_MS` to mask jitter would authorize failover from hours-old cached data after Anthropic API outages; ignoring invalid `utilization_precise` would hide corrupt payloads. *Root fix:* bound only `RESET_JITTER_TOLERANCE_MS = 5_000` and `WINDOW_PCT_MATCH_TOLERANCE = 0.6`, fail closed on non-null invalid precise values, and keep strict UUID + 120 s freshness gates.
2. **Deduplicating Claude accounts only by filesystem path (`same_profile_root`) or re-parsing `.claude.json` $O(N^2)$ on the UI thread:** Distinct directories can hold credentials for the same `accountUuid`, while uncached disk parses degrade UI latency. *Root fix:* extract zero-secret `ClaudeAccountIdentity` via `quota::claude_account_identity`, cache UUIDs in the 256-entry mtime-keyed `CLAUDE_UUID_CACHE` with $O(N)$ pre-resolution, and exclude same-UUID siblings across all failover and exhaustion checks.
3. **Collapsing Claude account cards to `0% Exhausted` when only a model-scoped window (e.g., `Weekly · Fable`) is saturated:** Hides healthy `All models` capacity and triggers misleading alarms. *Root fix:* drive card percentage, status badge, and reset summary from general `primary_quota_limits`, and surface `>= 90%` model-scoped caps as a concise suffix (`· <Model> <rem>%`).
4. **Writing per-agent overrides into `maestro-sessions.json`:** `maestro-sessions.json` contains live `aiLogs` transcripts and is actively rewritten by Maestro; concurrent edits risk transcript loss. *Root fix:* store all per-agent routing and opt-outs in Trogdor's `<data_dir>/maestro-agent-routes.json` (`src/shim.rs`) and restrict `maestro-sessions.json` strictly to read-only streaming fallback when `maestro-cli` is offline.
5. **Polling `ps` / `lsof` or opening SQLite inside `trogdor shim`:** Spawning extra processes or touching SQLite on every CLI turn adds latency, lock contention, and failure modes to Maestro's hot path. *Root fix:* single-read route attribution + pre-`exec` `0600` `maestro-turns/<agent-id>.json` (16 KiB cap) probed in-process via `is_turn_pid_alive`.
6. **Rewriting `maestro-agent-routes.json` after `maestro-cli update-agent --convert`, or auto-replaying failed conversions:** Post-writing leaks an immediate post-conversion turn onto the wrong account, while silent auto-replay loops risk double-converting or mutating a resumed session. *Root fix:* pre-write tool-gated route atomically inside the lock while idle, verify strict JSON exit, roll back cleanly on failure, record in `maestro_failed_switches`, and require explicit user action.
