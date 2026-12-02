# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

The release workflow attaches this whole file as the GitHub Release
body (`body_path: CHANGELOG.md` in `.github/workflows/release.yml`). The
`[0.1.0]` section below contains the planned notes for tag `v0.1.0`.
No public release had been published as of December 1, 2026.

## Unreleased

- Accounts: launch a selected CLI account directly in a terminal without changing the system default, including observed Crew profiles. Reuse shared profile and terminal isolation; preserve concurrent sessions across default switches.
- Accounts: separate macOS desktop profiles for installed Claude, Codex, and Antigravity, with first-use sign-in guidance and unsupported/missing-app recovery.

### Added

- Opt-in RC update channel in Settings → About and CLI `update --channel rc`,
  with persisted preference, semantic version selection, and stable graduation.
- Tag-driven RC and stable release publishing after platform checks, signing,
  notarization and complete artifact/checksum uploads. Stable tags must be on
  main; manual dry runs validate packaging without publishing.

### Fixed

- Stop repeating Fix PATH after a successful shim repair when the desktop still
  has an older PATH. Show shell configuration separately from actual process
  resolution, while retaining warnings for missing scripts or damaged profiles.
- Preserve successful macOS packaging exit status during signing cleanup and
  give Windows timestamp fixtures the write access required by that platform.
- Reject unsupported POSIX shim installation on Windows before writing files;
  native Windows provider launches remain available.
- Reject backslashes in raw update archive paths before Windows can normalize
  them into directory separators.

- Recognize platform-specific lock contention when waiting for desktop relaunch,
  including Windows; keep caller pipes out of detached Windows CLI monitors so
  `trogdor start` returns when its output is captured. Make native-client test
  startup deterministic across Unix
  runners and keep platform-specific code clean under strict CI warnings.

- Label Antigravity's moving full-quota reset dates as estimates while retaining
  the provider's reported times and observation age. Partial and exhausted
  windows retain their exact reset dates.
- Use shared timestamp validation for Codex API, native and log reset fields;
  reject epoch placeholders and preserve seconds/milliseconds and explicit UTC
  offsets. Duplicate quota windows use the latest reset rather than the earliest.

- Preserve original observation times for matching native Claude quota snapshots,
  including scoped weekly windows. Newer local snapshots refresh existing
  last-known readings; unknown-age responses no longer wait a full standby day.
- Offer selected-account native recovery for last-known Claude readings while
  preserving provider cooldowns and excluding unconfirmed quota from routing.
- Merge quota availability notes with their readings so an older “unavailable”
  summary cannot reappear beneath successfully displayed native limits.
- Treat an empty public release feed as **No published release**, with actionable
  connection and rate-limit errors. Wait for the old desktop lock during update
  relaunch so the replacement does not fail as a duplicate instance.
- Align installation, signing, optional Intel packaging, provider capacity,
  Claude import budgets and update documentation with the implementation.

## [0.1.0] - planned

Planned first public release of Trogdor, a local desktop monitor and router for AI
command-line accounts. One Rust process draws the window, watches usage, and
plays the bundled soundtrack. Native CLI sessions stay separate processes.

Release files, for each version, OS, and architecture the workflow builds:

- `trogdor-<version>-<os>-<arch>.tar.gz` is the archive the in-app updater
  selects, including on Windows.
- `Trogdor-<version>-macos-<arch>.dmg` is the macOS disk image.
- `trogdor-<version>-windows-x86_64.zip` is the Windows download. The updater
  does not select the zip.
- `SHA256SUMS` lists each file as 64 hex digits, two spaces, then the basename.

### Added

- Desktop app (`trogdor-desktop`) and CLI (`trogdor`) sharing one library.
  macOS ships both inside `Trogdor.app`. Linux and Windows build from source
  or from the release archives. Five themes ship with their own flame palettes:
  Graphite, Paper, Midnight, Dre-Synth, and Pedurple.
- Crew compatibility on first launch when Crew is detected, with a saved
  Crew / standalone switch. Standalone mode owns private account setup, import,
  and routing for new launches and managed conversation turns. Existing
  processes stay pinned to the profile they started with.
- System-wide CLI shims (`trogdor shims install|status|fix-path|use|clear|uninstall`)
  for `agy`, `claude`, `codex`, `grok`, and `gemini`. Drain-then-Flip applies a
  new default only after the tool has been idle. `TROGDOR_BYPASS_SHIM=1` skips
  the saved default for one command. Already-open terminals need a shell reload
  (`source ~/.zshrc` on macOS zsh).
- Maestro shim integration (`trogdor shims maestro status|enable|disable`).
  Enable writes each provider `customPath` at `~/.trogdor/shims/<tool>`.
  Already-running Maestro agents stay pinned. Gemini's tool type is `gemini-cli`.
- In-process quota reads for Codex (including banked reset credits, displayed
  and never redeemed), Claude (including extra usage), Antigravity
  (`POST https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary`),
  Grok and OpenRouter, plus observation-only Gemini and Copilot adapters.
  At most four HTTPS probes run at once.
  Standby accounts use a slower cadence. The account named in
  `active-defaults.json` stays on the active cadence. A depleted-account alert
  is suppressed when that provider's system default is already a different
  enabled, healthy account under the routing threshold.
- One-click Continue and handoff: harvested context preview, compaction for
  OpenRouter and Ollama destinations, Ollama local handoffs, and isolated
  profile launches. Managed multi-turn routing stays on Conversation and
  `trogdor chat`.
- In-app updates. `trogdor update check` reads the GitHub release and does not
  download. `trogdor update install` verifies `SHA256SUMS` and, on a writable
  signed macOS `.app`, verifies the code signature before replacing it.
  Settings → About can check on launch and never installs by itself.
- Accounts grid, usage burn charts, provider pages, OpenRouter balance and
  model catalog, reversible local account removal, and two bundled music tracks.

### Security

- Quota monitoring does not send inference or copy secrets into logs or snapshots.
  Direct reads do not refresh credentials; the isolated Claude fallback may let
  Claude refresh its own credentials. See [SECURITY.md](SECURITY.md).
- Unknown or stale quota cannot authorize automatic routing. A disabled
  Antigravity `gemini-5h` bucket counts only when the weekly Gemini window has
  at most 1% remaining.
- Private Unix files are created mode `0600` and private directories mode
  `0700`. Storage paths reject symlinks and Windows reparse points. The updater
  rejects checksum mismatches, archive path escapes, and a macOS bundle whose
  identifier is not `dev.trogdor.desktop`.

[0.1.0]: https://github.com/openasocket/Trogdor/releases/tag/v0.1.0
