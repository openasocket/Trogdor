//! Maestro shim integration contract. Read-only inspection of Maestro's CLI
//! resolution. This module does not mutate Maestro files.
//!
//! Supported pin, and the only field later tasks may write: provider
//! `customPath` in `~/Library/Application Support/maestro/maestro-agent-configs.json`.
//!
//! ```text
//! { "configs": { "<toolType>": { "customPath": "/Users/<user>/.trogdor/shims/<binary>", "...": "preserved" } } }
//! ```
//!
//! `maestro-cli settings agent set <toolType> customPath <path>` writes that
//! key. Maestro expands a leading `~/`, then requires a regular executable
//! file (`checkCustomPath`). An empty string is unset. Unknown top-level keys
//! and every other key inside `configs[<toolType>]` (`model`, `effort`,
//! `printTimeout`, `contextWindow`, `reasoningEffort`, …) must be copied
//! verbatim. There is no binary path in `maestro-settings.json`.
//!
//! Local spawn order (`locateProviderBinary` / `resolveAgentBinary`):
//! 1. `sessions[].customPath` in `maestro-sessions.json`, when it is a
//!    non-empty executable path. `update-agent --custom-path` writes this
//!    session field, not the provider field. Do not rewrite
//!    `maestro-sessions.json`: the same objects hold transcripts (`aiLogs`).
//! 2. `configs[<toolType>].customPath` (the system-wide pin).
//! 3. PATH search for `binaryName`. Spawn PATH is the login-interactive shell
//!    PATH (`zsh -l -i`, 2s timeout) and then the app process PATH. The
//!    desktop process PATH is `/usr/bin:/bin:/usr/sbin:/sbin`, so a failed
//!    shell probe does not see Homebrew. A shell PATH that happens to list
//!    `~/.trogdor/shims` first is incidental auto-discovery, not this pin.
//!    With no `customPath`, a Homebrew install is what resolves
//!    `/opt/homebrew/bin/agy`.
//!
//! SSH sessions use only `sessions[].customPath` (else the remote binary
//! name). Provider `customPath` does not retarget them.
//!
//! Tool types and the headless argv Maestro actually builds. The shim name
//! `gemini` is Maestro toolType `gemini-cli` (hidden, binary `gemini`). There
//! is no `gemini` toolType; writing `configs.gemini.customPath` is ignored.
//!
//! | Shim | toolType | binary | Non-interactive argv |
//! | --- | --- | --- | --- |
//! | agy | `antigravity` | agy | `--output-format stream-json`, `-p`, `--print-timeout` from `printTimeout` |
//! | claude | `claude-code` | claude | `--print --verbose --output-format stream-json` |
//! | codex | `codex` | codex | `exec` plus `--json` (not `stream-json`, not `-p`) |
//! | grok | `grok` | grok | `--output-format streaming-json`, `-p` or `--prompt-file` |
//! | gemini | `gemini-cli` | gemini | `--output-format stream-json`, `-p` |
//!
//! The path is read when a turn is spawned. Writing `customPath` does not
//! restart Maestro and does not retarget an already-running PID. Do not set
//! `customEnvVars` for `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, or `AGY_CONFIG_DIR`:
//! a non-empty parent value makes `trogdor shim` pass through
//! (`caller_explicit_override`) and skip profile isolation. The same bypass
//! applies when `HOME` is already not the real OS home (agy, grok, gemini).
//!
//! `trogdor shim <tool> -- …` on Unix `exec`s the real binary. With a saved
//! default and a clean parent env, stdout is byte-identical to the child,
//! stderr stays empty, and the child's exit code is unchanged. Isolation then
//! sets `CLAUDE_CONFIG_DIR` or `CODEX_HOME`, or for agy overrides `HOME`,
//! `AGY_CONFIG_DIR`, `ANTIGRAVITY_APP_DATA_DIR`, and
//! `AGY_CLI_FORCE_FILE_TOKEN_STORAGE` when that profile uses file tokens.
//! Verified with stand-in binaries (no live provider call) for
//! `trogdor shim agy -- --output-format stream-json -p hi` and the claude and
//! codex argv above.
