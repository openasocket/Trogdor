# Security policy

Trogdor is a local monitor and router. It reads provider quotas and local
usage so you can pick an account. It is not a sandbox against another process
running as the same OS user.

## Supported versions

| Version | Supported |
| --- | --- |
| 0.1.x | Yes |

Security fixes for 0.1.x ship as a later 0.1 patch or as 0.2.0. There is no
separate LTS branch.

## Reporting a vulnerability

Use a private GitHub Security Advisory:

[https://github.com/openasocket/Trogdor/security/advisories/new](https://github.com/openasocket/Trogdor/security/advisories/new)

Do not open a public issue, pull request, or discussion for an unfixed
vulnerability. Do not include live tokens, API keys, session cookies,
credential-file contents, or private transcripts. A profile path and the
provider name are enough to describe a file-handling bug. If you need to show
a payload, replace secrets with a fixed placeholder such as `REDACTED`.

What to include:

- The Trogdor version (`trogdor --version`) and the OS.
- The command or screen that reaches the bug.
- Whether the issue is a quota mis-read, a routing decision, a file write, an
  update, or a shim.
- The smallest fixture that reproduces it, with secrets removed.

We acknowledge private reports on the advisory. Please allow a few days before
asking for a status. A fix lands in a release before the details are made
public, unless you and the maintainer agree to a different timeline.

## Read-only quota model

Monitoring reads quotas with in-process HTTPS. Requests use fixed provider
hosts, refuse redirects, proxies, and transport retries, and bound the response
size. The reader does not refresh OAuth tokens, change keychain ACLs, start a
browser, start an MCP server, or send an inference request.

Per-account reset credits — Codex (`rate-limit-reset-credits`), Claude (`?cedar_ember=1&skip_spend=1`), Antigravity (`bankedResets`), and Grok embedded reset credits — are displayed read-only and never redeemed. Grok 2.0+ queries Cursor's read-only `DashboardService/GetCurrentPeriodUsage` endpoint when an unexpired `cursor::session` is present, falling back to `cli-chat-proxy.grok.com/v1/billing?format=credits`. OpenRouter calls are metadata GETs (current key, credits, models, and optional activity). They do not create keys or spend credits on a completion.

The **Resets** tab also polls advisory public reset feeds (`claude-resets.com/data/{resets,summary}.json` and `codex-reset.com/api/{forecast,timeline}`, capped at 512 KiB per response, refreshed every 30 minutes). Those public feeds are display-only and never renew `Limit::fresh` or authorize routing.

Desktop Claude checks enable a native fallback after a locked keychain or HTTP
401/403. The native client runs in the selected canonical profile, with a private
empty working directory, a minimal environment, safe mode, no tools, no custom
MCP servers, and no session persistence. Trogdor sends only initialize, get_usage,
and end_session control requests. Claude may refresh its own credentials through
its normal mechanisms. No token is transferred back to Trogdor by this protocol.
At most two native clients share the four-probe limit, with a ten-second deadline
and a bounded shutdown grace period. Unix process groups are terminated on
completion, timeout, or cancellation. Windows uses no-window child execution.

HTTP 429 never triggers a native process or bypasses its cooldown. For missing or
unconfirmed quota, the desktop can read Claude's local `cachedUsageUtilization` snapshot
without a request. Its account UUID must match the profile, percentages must be
valid, and its timestamp cannot be in the future. These values retain their
original age and remain unconfirmed; the retry deadline is preserved. A newer
snapshot can update existing last-known values; an older snapshot cannot replace
a newer response with unknown age. The control response itself omits age, so its
timestamp is attached only when its window labels, percentages and reset times
match the validated account cache. Failed native checks back off for 15 minutes
unless explicitly refreshed. Successful native results with unknown age use the
base cadence, not the standby day. All native readings remain last known and
cannot authorize routing. Empty responses never imply available quota.
Generic CLI/library probes and offline captures do not enable this fallback.

**Open Claude** is an explicit selected-account recovery action for failed or
last-known native reads; sign-in happens only if needed in the client. On macOS, **Allow Keychain
access** remains an explicit direct-read authorization action. A process-wide
lock isolates its OS dialog from silent Trogdor readers and restores the prior
Keychain interaction setting afterwards. Trogdor never changes Keychain ACLs.
Native Claude may request its own OS authorization if required.

**Background session keep-alive** (`Settings → Refresh`, strictly **off by default** and always disabled in `--demo`, `--capture`, and generic library probes) lets the desktop proactively refresh expiring 60-minute Antigravity OAuth sessions ~5 minutes before expiry (or when a saved refresh token is pending) by invoking the real non-shim `agy --no-server usage --json` binary headlessly in the canonical profile directory. It runs with a private empty working directory, a minimal environment, `stdin`/`stdout`/`stderr` closed, `BROWSER=/usr/bin/false`, `NO_BROWSER=1`, `DISABLE_AUTOUPDATER=1`, `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1` when file token storage is present (avoiding macOS Keychain prompts), a 15-second deadline, Unix process-group reaping, Windows `CREATE_NO_WINDOW`, and a 15-minute per-account cooldown. It sends zero inference requests, never launches a browser or terminal window, never bypasses HTTP 429 cooldowns, and immediately re-verifies quota via Trogdor's read-only HTTPS reader.

A failed read keeps the previous observation and its original age. Unknown,
stale, or partial quota is not treated as remaining capacity.

## Logs and snapshots

Quota errors are summarized. They do not include raw protocol bodies, access
tokens, or credential-file contents. Credential bytes used for a probe sit in
process memory and are zeroized when that parse finishes. Snapshots, routing
receipts, and the Crew telemetry cache are a zero-secret account contract:
usage counters, window labels, and timestamps, not secrets.

`monitor.log` is the detached monitor's stderr, capped at 1 MiB, and is
refused when the path is a symlink. Continue / handoff previews redact common
secret shapes before they are shown or copied. Conversation checkpoints are
different: they store the conversation text and reported tool activity you
asked Trogdor to keep. Export those only when you mean to.

Do not file a bug report that pastes `monitor.log` until you have checked it
for anything you typed into a provider CLI.

## Private files

On Unix, new secret-bearing files are created mode `0600` and private
directories mode `0700`. That covers profile storage, `active-defaults.json`
and its lock, Maestro config backups, `maestro-agent-routes.json`/`.lock`,
`maestro-turns/<agent-id>.json`, `maestro-switch-history.json`/`.lock`,
`maestro-session-aliases.json`/`.lock`, and updater download staging. On macOS,
overridden `HOME` profiles bootstrap an isolated per-profile Keychain, and
isolated profile launches inherit host `DOCKER_CONFIG`, `DOCKER_HOST`
(capped at `<= 103` bytes), `RUSTUP_HOME`, `CARGO_HOME`, and
`GIT_CONFIG_GLOBAL` while rejecting symlinks. Shim scripts under
`~/.trogdor/shims` are mode `0755` so the shell can execute them. They live
inside the mode `0700` `~/.trogdor` directory, which others cannot traverse.
Shell rc edits keep the file's existing mode, or `0644` when the file is new,
because those are your shell profiles rather than a secret store.

`trogdor reset-system` requires explicit `--yes` confirmation (and supports
`--dry-run`, `--keep-extra-profiles`, and `--keep-keychain`). It never modifies
or deletes native single-account provider profiles (`~/.claude`, `~/.codex`,
`~/.grok`, `~/.gemini`, `~/.antigravity`) or default Keychain entries.

Windows has no Unix mode bits. Private storage relies on the per-user
directory ACL. A shared or world-writable data directory is outside the model.

## Symlink and path escapes

Storage, profile, shim, Maestro config, and updater paths call
`reject_symlink_ancestors`. A symlink or Windows reparse point anywhere on the
path is rejected, except the macOS system aliases `/tmp`, `/var`, and `/etc`.
The final path must itself be a real file or directory of the expected type.
Locks that guard defaults and Maestro backups open with `O_NOFOLLOW` on Unix.

The updater refuses an archive entry that escapes the extract directory,
replaces a symlink, or is not a regular file. Checksum inputs must be regular
files. A shell profile that is itself a symlink is skipped; `shims install`
prints the line to add by hand instead of writing through the link.

This stops Trogdor from following a link out of the directory you named. It
does not stop a hostile program running as the same user from swapping a
directory after the check.

## Fail-closed routing and alerts

Automatic routing requires a fresh, complete quota observation inside the
policy freshness window. Unknown, stale, malformed, or incomplete windows
cannot authorize a launch. A later complete response replaces that retained
state. Out-of-order observations cannot overwrite a newer one. Dry-run
decisions roll back.

Antigravity's quota summary must include both Gemini windows. A disabled
`gemini-5h` bucket is kept only when `gemini-weekly` has at most 5% remaining
(`0.0..=0.05`). Any other missing, duplicate, or disabled Gemini pair rejects
the whole summary. A rejected summary does not become "quota available".

Limit alerts use the same freshness rule. A depleted account does not alert
when `active-defaults.json` already points that provider at a different
account that is enabled, healthy, and under the routing threshold. The alert
still fires when that default is missing, disabled, unhealthy, depleted, or
the same profile. Unknown quota never counts as healthy for this suppression.

`trogdor run PROVIDER --account NAME` can target an account that has not been
verified yet. It still rejects a known exceeded limit and a disabled account.
Global provider exclusions apply to explicit launches. Managed turns recheck
the exact account inside the reservation transaction. A failed turn stays
pending for review and is not replayed.

## Verified updates

`trogdor update check` reads GitHub Releases over HTTPS: the latest published
stable release on the default `stable` channel, or up to 100 recent published
releases (`X.Y.Z` and `X.Y.Z-rc.N`, excluding drafts, alpha/beta tags, and
inconsistent prerelease flags) when opted into `--channel rc` (or **Settings →
About → Include release candidates (RC)**). A 404 or empty matching feed means
no published release is available; draft releases and CI artifacts cannot be
installed through it. Connection, rate-limit, and other HTTP failures remain
errors. Checks on launch never install. Asset URLs must be `https` on
`github.com`, `objects.githubusercontent.com`, or
`release-assets.githubusercontent.com`, with no userinfo and no unexpected
path.

`trogdor update install` downloads `SHA256SUMS` and the platform archive
`trogdor-<version>-<os>-<arch>.tar.gz`. The checksum line is 64 hex digits,
two spaces (or space-asterisk), then the basename. The digest compare does not
stop at the first differing byte. A symlink is not a valid archive or checksum
file. The download is capped at 128 MiB. Extraction rejects path escapes and
oversize entries.

On macOS, an in-place install runs only when the running app is `Trogdor.app`
in `/Applications` or `~/Applications`, the parent directory is writable, and
the path is not a symlink. Before the swap, `/usr/bin/codesign --verify --deep
--strict` must succeed and the signature identifier must be
`dev.trogdor.desktop`. Any other identifier, a missing identifier, or a failed
`codesign` aborts the install. Linux and Windows verify the archive and leave
it in the data directory. They do not replace the running binary in place.

Desktop relaunch starts a replacement that waits up to 30 seconds for the old
desktop lock before creating a window or monitor. Ordinary duplicate launches
still fail immediately; the lock is never stolen.

Demonstration and capture stores cannot check or install. The updater does not
open `state.sqlite3`, `active-defaults.json`, or account credentials.

`tests/updater.rs` covers checksum match and mismatch, hostile URLs, and tar
traversal. It does not execute `codesign` or an in-place `.app` swap. Those
branches stay fail-closed in `src/updater.rs` and are not claimed as tested on
a signed build.

## What this policy does not cover

Provider CLIs, Crew, Maestro, and the operating system have their own update
and credential stores. Trogdor does not audit them. A shim only changes where
a *new* process starts. It does not move a process that is already running.
Same-user malware that can write your home directory can write these files
too. The permissions above are for other local accounts and for accidental
world-readable copies, not for a hostile program with your uid.
