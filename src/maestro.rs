//! Maestro shim integration. The read-only contract below is the only pin
//! `enable_maestro_shims` / `disable_maestro_shims` may write.
//!
//! Writes are limited to `configs[<toolType>].customPath` in
//! `maestro-agent-configs.json`. Gemini's toolType is `gemini-cli` (there is
//! no `gemini` key). Each mutation saves a mode `0600` pre-edit backup under
//! the Trogdor data directory's `maestro-backups/`, then replaces the config
//! with a temp file, `fsync`, and `rename` while holding an exclusive lock in
//! that backup directory. `enable_maestro_shims` and `disable_maestro_shims`
//! never restart Maestro, never signal a running PID, and never open
//! `maestro-sessions.json` or `maestro-settings.json`. Read-only fleet
//! discovery (`collect_maestro_fleet`) may stream `maestro-sessions.json` only
//! as a fallback when `maestro-cli` is unavailable, never mutating it.
//!
//! `trogdor shims maestro status|enable|disable` and Settings → System shims
//! call the three functions below. Neither path restarts Maestro.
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

use crate::{
    profiles,
    shim::{self, ShimTool},
};
use anyhow::{Context, Result, bail, ensure};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{BufReader, Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub const AGENT_CONFIGS_FILE: &str = "maestro-agent-configs.json";
pub const MAX_MAESTRO_CONFIG_BYTES: usize = 1024 * 1024;
const MAX_MAESTRO_GROUPS_BYTES: usize = 256 * 1024;
const MAX_MAESTRO_SESSIONS_BYTES: usize = 64 * 1024 * 1024;
const MAX_MAESTRO_DISCOVERY_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_MAESTRO_UPDATE_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_MAESTRO_SWITCH_HISTORY: usize = 200;
const MAX_MAESTRO_SWITCH_HISTORY_BYTES: usize = 512 * 1024;
const MAESTRO_FLEET_CLI_TIMEOUT: Duration = Duration::from_secs(4);
const MAESTRO_UPDATE_CLI_TIMEOUT: Duration = Duration::from_secs(30);
const BACKUP_VERSION: u32 = 1;
const MAX_BACKUP_BYTES: usize = MAX_MAESTRO_CONFIG_BYTES * 2 + 4096;
const MAX_MAESTRO_CAPABILITY_SCAN_BYTES: u64 = 32 * 1024 * 1024;
const MAESTRO_CAPABILITY_CHUNK_BYTES: usize = 64 * 1024;
const MAX_MAESTRO_CAPABILITIES_MANIFEST_BYTES: usize = 16 * 1024;
const MAESTRO_CAPABILITIES_MANIFEST_FILE: &str = "trogdor-capabilities.json";
const MAESTRO_ROLLOVER_MARKERS: [&[u8]; 2] =
    [b"MAESTRO_SESSION_ROLLOVER", b"maestro_session_rollover"];

/// Maestro's provider key for a shim tool. Gemini is `gemini-cli`, not `gemini`.
pub fn maestro_tool_type(tool: ShimTool) -> &'static str {
    match tool {
        ShimTool::Antigravity => "antigravity",
        ShimTool::Claude => "claude-code",
        ShimTool::Codex => "codex",
        ShimTool::Grok => "grok",
        ShimTool::Gemini => "gemini-cli",
    }
}

/// Map a Maestro `toolType` string back to a Trogdor `ShimTool`.
pub fn shim_tool_from_maestro_type(tool_type: &str) -> Option<ShimTool> {
    match tool_type.trim().to_ascii_lowercase().as_str() {
        "antigravity" | "agy" => Some(ShimTool::Antigravity),
        "claude-code" | "claude" => Some(ShimTool::Claude),
        "codex" => Some(ShimTool::Codex),
        "grok" => Some(ShimTool::Grok),
        "gemini-cli" | "gemini" => Some(ShimTool::Gemini),
        _ => None,
    }
}

/// Locate Maestro's bundled CLI script (`/Applications/Maestro.app/Contents/Resources/maestro-cli.js`
/// on macOS; `TROGDOR_MAESTRO_CLI_PATH` override is strictly gated to `#[cfg(test)]`).
pub fn default_maestro_cli_path() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(override_path) = std::env::var_os("TROGDOR_MAESTRO_CLI_PATH") {
        if override_path.is_empty() {
            return None;
        }
        let path = PathBuf::from(override_path);
        return fs::symlink_metadata(&path).is_ok().then_some(path);
    }
    #[cfg(target_os = "macos")]
    {
        let bundled = PathBuf::from("/Applications/Maestro.app/Contents/Resources/maestro-cli.js");
        if fs::symlink_metadata(&bundled).is_ok() {
            return Some(bundled);
        }
    }
    None
}

/// Platform data directory for `home`, matching `ProjectDirs::from("dev", "Trogdor", "Trogdor")`.
/// Ambient `XDG_*` variables are ignored so a caller-supplied home cannot be redirected.
pub fn trogdor_data_dir(home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home.join("Library/Application Support/dev.Trogdor.Trogdor")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        home.join(".local/share/trogdor")
    }
    #[cfg(windows)]
    {
        home.join("AppData/Roaming/Trogdor/Trogdor/data")
    }
}

pub fn maestro_backup_dir(home: &Path) -> PathBuf {
    trogdor_data_dir(home).join("maestro-backups")
}

/// Maestro's application-support directory for `home`.
/// On macOS this is the live store `~/Library/Application Support/maestro`.
pub fn default_maestro_dir(home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home.join("Library/Application Support/maestro")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        home.join(".config/maestro")
    }
    #[cfg(windows)]
    {
        home.join("AppData/Roaming/maestro")
    }
}

/// Status pill shared by the CLI and Settings. Partial stays "Not connected";
/// the per-tool rows show which providers are already pinned.
pub fn connection_pill(connection: MaestroConnection) -> &'static str {
    match connection {
        MaestroConnection::Connected => "Connected",
        MaestroConnection::Disconnected | MaestroConnection::Partial => "Not connected",
        MaestroConnection::NotInstalled => "Maestro not found",
    }
}

pub fn connection_slug(connection: MaestroConnection) -> &'static str {
    match connection {
        MaestroConnection::NotInstalled => "not_installed",
        MaestroConnection::Disconnected => "disconnected",
        MaestroConnection::Partial => "partial",
        MaestroConnection::Connected => "connected",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaestroConnection {
    /// Maestro's data directory is not on disk.
    NotInstalled,
    /// Maestro is present and no supported provider `customPath` is a Trogdor shim.
    Disconnected,
    /// At least one supported provider points at a Trogdor shim, and at least one does not.
    Partial,
    /// Every supported provider `customPath` is `~/.trogdor/shims/<binary>`.
    Connected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaestroRolloverSupport {
    /// Installed Maestro advertises `MAESTRO_SESSION_ROLLOVER` / handles `maestro_session_rollover` frames (Option 1).
    NativeHandshake,
    /// Installed Maestro was detected, but does not advertise native rollover; Trogdor shim uses session-ID aliasing fallback (Option 2).
    ShimAliasingFallback,
    /// Maestro installation/bundle could not be located on disk; runtime env detection in the shim still applies when launched by Maestro.
    Unknown,
}

impl MaestroRolloverSupport {
    pub fn slug(self) -> &'static str {
        match self {
            Self::NativeHandshake => "native_handshake",
            Self::ShimAliasingFallback => "shim_aliasing_fallback",
            Self::Unknown => "unknown",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NativeHandshake => "Native handshake",
            Self::ShimAliasingFallback => "Shim aliasing fallback",
            Self::Unknown => "Unknown (runtime-detected)",
        }
    }
}

/// Probe the installed Maestro bundle for native session rollover handshake support.
/// Read-only, bounded (max 32 MiB streaming scan, zero subprocesses, never reads `app.asar`),
/// and fails closed to `Unknown` on missing files, directories, symlinks, or read errors.
pub fn detect_maestro_rollover_support() -> MaestroRolloverSupport {
    let cli_path = default_maestro_cli_path();
    detect_maestro_rollover_support_at(cli_path.as_deref())
}

/// Probe a Maestro CLI script path (and optional sibling `trogdor-capabilities.json`)
/// for native session rollover handshake support.
pub fn detect_maestro_rollover_support_at(cli_path: Option<&Path>) -> MaestroRolloverSupport {
    let Some(path) = cli_path else {
        return MaestroRolloverSupport::Unknown;
    };
    let Ok(meta) = fs::symlink_metadata(path) else {
        return MaestroRolloverSupport::Unknown;
    };
    if profiles::is_link(&meta) || !meta.is_file() {
        return MaestroRolloverSupport::Unknown;
    }
    if profiles::reject_symlink_ancestors(path, "Maestro CLI").is_err() {
        return MaestroRolloverSupport::Unknown;
    }
    let Ok(file) = profiles::read_file(path) else {
        return MaestroRolloverSupport::Unknown;
    };
    match stream_contains_any_marker(
        file,
        &MAESTRO_ROLLOVER_MARKERS,
        MAX_MAESTRO_CAPABILITY_SCAN_BYTES,
        MAESTRO_CAPABILITY_CHUNK_BYTES,
    ) {
        Ok(true) => MaestroRolloverSupport::NativeHandshake,
        Ok(false) => {
            if probe_sibling_capabilities_manifest(path) {
                MaestroRolloverSupport::NativeHandshake
            } else {
                MaestroRolloverSupport::ShimAliasingFallback
            }
        }
        Err(_) => MaestroRolloverSupport::Unknown,
    }
}

fn probe_sibling_capabilities_manifest(cli_path: &Path) -> bool {
    let Some(dir) = cli_path.parent() else {
        return false;
    };
    let manifest_path = dir.join(MAESTRO_CAPABILITIES_MANIFEST_FILE);
    let Ok(meta) = fs::symlink_metadata(&manifest_path) else {
        return false;
    };
    if profiles::is_link(&meta) || !meta.is_file() {
        return false;
    }
    if profiles::reject_symlink_ancestors(&manifest_path, "Maestro capabilities manifest").is_err()
    {
        return false;
    }
    let Ok(bytes) = profiles::read_bounded(&manifest_path, MAX_MAESTRO_CAPABILITIES_MANIFEST_BYTES)
    else {
        return false;
    };
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };

    const BOOL_KEYS: [&str; 4] = [
        "MAESTRO_SESSION_ROLLOVER",
        "maestro_session_rollover",
        "sessionRollover",
        "session_rollover",
    ];
    if BOOL_KEYS
        .iter()
        .any(|key| obj.get(*key).and_then(Value::as_bool) == Some(true))
    {
        return true;
    }
    if obj
        .get("rollover")
        .and_then(Value::as_str)
        .is_some_and(|mode| mode == "native_handshake" || mode == "native")
    {
        return true;
    }
    if let Some(caps) = obj.get("capabilities").and_then(Value::as_array)
        && caps.iter().filter_map(Value::as_str).any(|cap| {
            cap == "MAESTRO_SESSION_ROLLOVER"
                || cap == "maestro_session_rollover"
                || cap == "native_handshake"
        })
    {
        return true;
    }
    false
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    let Some((&first, rest)) = needle.split_first() else {
        return true;
    };
    let Some(last_start) = haystack.len().checked_sub(needle.len()) else {
        return false;
    };
    let mut idx = 0;
    while idx <= last_start {
        let Some(rel) = haystack[idx..=last_start].iter().position(|&b| b == first) else {
            return false;
        };
        let pos = idx + rel;
        if haystack[pos + 1..pos + needle.len()] == *rest {
            return true;
        }
        idx = pos + 1;
    }
    false
}

fn stream_contains_any_marker<R: Read>(
    reader: R,
    markers: &[&[u8]],
    max_bytes: u64,
    chunk_bytes: usize,
) -> std::io::Result<bool> {
    let max_marker_len = markers.iter().map(|m| m.len()).max().unwrap_or(0);
    if max_marker_len == 0 {
        return Ok(false);
    }
    let overlap = max_marker_len.saturating_sub(1);
    let chunk = chunk_bytes.max(1);
    let mut limited = reader.take(max_bytes);
    let mut buf = vec![0u8; overlap + chunk];
    let mut carry = 0usize;

    loop {
        let read = match limited.read(&mut buf[carry..]) {
            Ok(0) => return Ok(false),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let window_len = carry + read;
        let window = &buf[..window_len];
        if markers.iter().any(|marker| contains_bytes(window, marker)) {
            return Ok(true);
        }
        let next_carry = window_len.min(overlap);
        buf.copy_within(window_len - next_carry..window_len, 0);
        carry = next_carry;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolWireState {
    /// Maestro is not installed, so this tool was not read.
    Unavailable,
    /// No usable `customPath`. Maestro auto-discovers a binary (often Homebrew).
    Unset,
    /// `customPath` is this tool's Trogdor shim.
    Shimmed,
    /// `customPath` is some other string. Maestro will not use the shim.
    Other(String),
    /// The provider entry or `customPath` is not a string Maestro can execute.
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolMaestroStatus {
    pub tool: ShimTool,
    pub tool_type: &'static str,
    pub state: ToolWireState,
    /// Non-empty `customEnvVars` keys in `maestro-agent-configs.json` that force
    /// `trogdor shim` to pass through (`caller_explicit_override`) and skip account routing.
    /// Stores key names only — never values.
    pub env_bypass_vars: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaestroShimStatus {
    pub connection: MaestroConnection,
    pub maestro_dir: PathBuf,
    pub config_path: PathBuf,
    pub shims_dir: PathBuf,
    pub tools: Vec<ToolMaestroStatus>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MaestroConfigBackup {
    version: u32,
    existed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body: Option<String>,
}

struct ConfigDoc {
    text: String,
    value: Value,
    mode: u32,
}

struct LoadedBackup {
    existed: bool,
    body: Option<String>,
}

struct PriorPin {
    /// When true, write `custom_path` back. When false, delete `customPath`.
    restore: bool,
    custom_path: Option<Value>,
}

enum Mutate {
    Enable,
    Disable,
}

/// Read-only Maestro shim status. Does not create directories or lock files.
pub fn detect_maestro_shim_status(home: &Path, maestro_dir: &Path) -> Result<MaestroShimStatus> {
    validate_roots(home, maestro_dir)?;
    let config_path = maestro_dir.join(AGENT_CONFIGS_FILE);
    let shims_dir = shim::shims_dir(home);
    match maestro_dir_state(maestro_dir)? {
        MaestroDir::Absent => Ok(status(
            MaestroConnection::NotInstalled,
            maestro_dir,
            &config_path,
            &shims_dir,
            unavailable_tools(),
        )),
        MaestroDir::Present => {
            let tools = match read_config(&config_path)? {
                None => unset_tools(),
                Some(doc) => tool_states(home, &doc.value)?,
            };
            let connection = rollup(&tools);
            Ok(status(
                connection,
                maestro_dir,
                &config_path,
                &shims_dir,
                tools,
            ))
        }
    }
}

/// Point supported Maestro provider configs at `~/.trogdor/shims/<binary>`.
/// Fails without changing Maestro when the shims are not installed or Maestro's
/// data directory is absent.
pub fn enable_maestro_shims(home: &Path, maestro_dir: &Path) -> Result<MaestroShimStatus> {
    validate_roots(home, maestro_dir)?;
    shim::require_installed_shims(home)?;
    match maestro_dir_state(maestro_dir)? {
        MaestroDir::Absent => bail!(
            "Maestro is not installed (no data directory at {}). Nothing was changed.",
            maestro_dir.display()
        ),
        MaestroDir::Present => {}
    }
    let _lock = acquire_maestro_lock(home)?;
    mutate_locked(home, maestro_dir, Mutate::Enable)?;
    detect_maestro_shim_status(home, maestro_dir)
}

/// Remove Trogdor shim `customPath` overrides. A prior non-shim path saved in
/// `maestro-backups/` is restored; otherwise the override is deleted so Maestro
/// auto-discovers. Does nothing when Maestro is not installed.
pub fn disable_maestro_shims(home: &Path, maestro_dir: &Path) -> Result<MaestroShimStatus> {
    validate_roots(home, maestro_dir)?;
    match maestro_dir_state(maestro_dir)? {
        MaestroDir::Absent => detect_maestro_shim_status(home, maestro_dir),
        MaestroDir::Present => {
            let _lock = acquire_maestro_lock(home)?;
            mutate_locked(home, maestro_dir, Mutate::Disable)?;
            detect_maestro_shim_status(home, maestro_dir)
        }
    }
}

fn validate_roots(home: &Path, maestro_dir: &Path) -> Result<()> {
    ensure!(home.is_absolute(), "Home directory must be absolute.");
    ensure!(
        maestro_dir.is_absolute(),
        "Maestro directory must be absolute."
    );
    Ok(())
}

enum MaestroDir {
    Absent,
    Present,
}

fn maestro_dir_state(maestro_dir: &Path) -> Result<MaestroDir> {
    match fs::symlink_metadata(maestro_dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(MaestroDir::Absent),
        Err(e) => Err(e.into()),
        Ok(meta) => {
            profiles::reject_symlink_ancestors(maestro_dir, "Maestro data directory")?;
            ensure!(
                !profiles::is_link(&meta) && meta.is_dir(),
                "Maestro data directory must be a real directory."
            );
            Ok(MaestroDir::Present)
        }
    }
}

fn status(
    connection: MaestroConnection,
    maestro_dir: &Path,
    config_path: &Path,
    shims_dir: &Path,
    tools: Vec<ToolMaestroStatus>,
) -> MaestroShimStatus {
    MaestroShimStatus {
        connection,
        maestro_dir: maestro_dir.to_path_buf(),
        config_path: config_path.to_path_buf(),
        shims_dir: shims_dir.to_path_buf(),
        tools,
    }
}

fn unavailable_tools() -> Vec<ToolMaestroStatus> {
    ShimTool::ALL
        .into_iter()
        .map(|tool| ToolMaestroStatus {
            tool,
            tool_type: maestro_tool_type(tool),
            state: ToolWireState::Unavailable,
            env_bypass_vars: Vec::new(),
        })
        .collect()
}

fn unset_tools() -> Vec<ToolMaestroStatus> {
    ShimTool::ALL
        .into_iter()
        .map(|tool| ToolMaestroStatus {
            tool,
            tool_type: maestro_tool_type(tool),
            state: ToolWireState::Unset,
            env_bypass_vars: Vec::new(),
        })
        .collect()
}

fn rollup(tools: &[ToolMaestroStatus]) -> MaestroConnection {
    let shimmed = tools
        .iter()
        .filter(|tool| tool.state == ToolWireState::Shimmed)
        .count();
    if shimmed == 0 {
        MaestroConnection::Disconnected
    } else if shimmed == tools.len() {
        MaestroConnection::Connected
    } else {
        MaestroConnection::Partial
    }
}

fn bypass_env_keys_for_tool(tool: ShimTool) -> &'static [&'static str] {
    match tool {
        ShimTool::Claude => &["CLAUDE_CONFIG_DIR"],
        ShimTool::Codex => &["CODEX_HOME"],
        ShimTool::Antigravity => &["AGY_CONFIG_DIR", "HOME"],
        ShimTool::Grok => &["GROK_HOME", "HOME"],
        ShimTool::Gemini => &["GEMINI_CLI_HOME", "GEMINI_CONFIG_DIR", "HOME"],
    }
}

fn detect_env_bypass_vars(tool: ShimTool, entry: &Value) -> Vec<String> {
    let Some(env_map) = entry.get("customEnvVars").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for &key in bypass_env_keys_for_tool(tool) {
        if let Some(val) = env_map.get(key)
            && val.as_str().is_some_and(|s| !s.trim().is_empty())
        {
            found.push(key.to_string());
        }
    }
    found
}

fn tool_states(home: &Path, root: &Value) -> Result<Vec<ToolMaestroStatus>> {
    ensure!(
        root.is_object(),
        "Maestro agent config must be a JSON object."
    );
    let configs = match root.get("configs") {
        None => None,
        Some(value) => {
            ensure!(value.is_object(), "Maestro configs must be a JSON object.");
            value.as_object()
        }
    };
    let mut tools = Vec::with_capacity(ShimTool::ALL.len());
    for tool in ShimTool::ALL {
        let tool_type = maestro_tool_type(tool);
        let entry_opt = configs.and_then(|map| map.get(tool_type));
        let state = match entry_opt {
            None => ToolWireState::Unset,
            Some(entry) if !entry.is_object() => ToolWireState::Invalid,
            Some(entry) => match entry.get("customPath") {
                None => ToolWireState::Unset,
                Some(Value::String(path)) if path.is_empty() => ToolWireState::Unset,
                Some(Value::String(path)) if is_our_shim(home, tool, path) => {
                    ToolWireState::Shimmed
                }
                Some(Value::String(path)) => ToolWireState::Other(path.clone()),
                Some(_) => ToolWireState::Invalid,
            },
        };
        let env_bypass_vars = entry_opt
            .filter(|e| e.is_object())
            .map(|e| detect_env_bypass_vars(tool, e))
            .unwrap_or_default();
        tools.push(ToolMaestroStatus {
            tool,
            tool_type,
            state,
            env_bypass_vars,
        });
    }
    Ok(tools)
}

fn mutate_locked(home: &Path, maestro_dir: &Path, op: Mutate) -> Result<()> {
    let config_path = maestro_dir.join(AGENT_CONFIGS_FILE);
    let current = read_config(&config_path)?;
    let backup_dir = maestro_backup_dir(home);
    let backups = load_backups(&backup_dir)?;
    let (next, delete_file) = match op {
        Mutate::Enable => {
            let mut value = current
                .as_ref()
                .map(|doc| doc.value.clone())
                .unwrap_or_else(|| Value::Object(Map::new()));
            if !apply_enable(&mut value, home)? {
                return Ok(());
            }
            (Some(value), false)
        }
        Mutate::Disable => {
            let Some(doc) = current.as_ref() else {
                return Ok(());
            };
            let mut value = doc.value.clone();
            if !apply_disable(&mut value, home, &backups)? {
                return Ok(());
            }
            let delete = value_is_empty_object(&value) && created_by_trogdor(&backups);
            if delete {
                (None, true)
            } else {
                (Some(value), false)
            }
        }
    };
    profiles::private_dir(&backup_dir)?;
    write_backup(
        &backup_dir,
        current.is_some(),
        current.as_ref().map(|doc| doc.text.as_str()),
        crate::now_ms(),
    )?;
    if delete_file {
        remove_config_file(&config_path)?;
        return Ok(());
    }
    let value = next.context("Maestro config update produced no document.")?;
    let mut bytes =
        serde_json::to_vec_pretty(&value).context("Could not encode Maestro agent config.")?;
    bytes.push(b'\n');
    let mode = current.as_ref().map(|doc| doc.mode).unwrap_or(0o644);
    write_config_atomic(&config_path, &bytes, mode)?;
    Ok(())
}

fn apply_enable(root: &mut Value, home: &Path) -> Result<bool> {
    let obj = root
        .as_object_mut()
        .context("Maestro agent config must be a JSON object.")?;
    if let Some(configs) = obj.get("configs") {
        ensure!(
            configs.is_object(),
            "Maestro configs must be a JSON object."
        );
        let configs = configs
            .as_object()
            .context("Maestro configs must be a JSON object.")?;
        for tool in ShimTool::ALL {
            let key = maestro_tool_type(tool);
            if let Some(entry) = configs.get(key) {
                ensure!(
                    entry.is_object(),
                    "Maestro config for {key} must be a JSON object."
                );
            }
        }
    } else {
        obj.insert("configs".to_string(), Value::Object(Map::new()));
    }
    let configs = obj
        .get_mut("configs")
        .and_then(Value::as_object_mut)
        .context("Maestro configs must be a JSON object.")?;
    let mut changed = false;
    for tool in ShimTool::ALL {
        let key = maestro_tool_type(tool);
        let path = shim_path_string(home, tool)?;
        if !configs.contains_key(key) {
            configs.insert(key.to_string(), Value::Object(Map::new()));
            changed = true;
        }
        let entry = configs
            .get_mut(key)
            .and_then(Value::as_object_mut)
            .with_context(|| format!("Maestro config for {key} must be a JSON object."))?;
        let already = entry
            .get("customPath")
            .and_then(Value::as_str)
            .is_some_and(|raw| is_our_shim(home, tool, raw));
        if !already {
            entry.insert("customPath".to_string(), Value::String(path));
            changed = true;
        }
    }
    Ok(changed)
}

fn apply_disable(root: &mut Value, home: &Path, backups: &[LoadedBackup]) -> Result<bool> {
    ensure!(
        root.is_object(),
        "Maestro agent config must be a JSON object."
    );
    let Some(configs_value) = root.get("configs") else {
        return Ok(false);
    };
    ensure!(
        configs_value.is_object(),
        "Maestro configs must be a JSON object."
    );
    let priors = priors_from_backups(home, backups)?;
    let mut changed = false;
    {
        let configs = root
            .get_mut("configs")
            .and_then(Value::as_object_mut)
            .context("Maestro configs must be a JSON object.")?;
        for (index, tool) in ShimTool::ALL.into_iter().enumerate() {
            let key = maestro_tool_type(tool);
            let Some(entry) = configs.get(key) else {
                continue;
            };
            if !entry.is_object() {
                continue;
            }
            let Some(raw) = entry.get("customPath").and_then(Value::as_str) else {
                continue;
            };
            if raw.is_empty() || !is_our_shim(home, tool, raw) {
                continue;
            }
            let prior = &priors[index];
            let empty = {
                let entry = configs
                    .get_mut(key)
                    .and_then(Value::as_object_mut)
                    .context("Maestro provider config must be a JSON object.")?;
                if prior.restore {
                    let Some(value) = prior.custom_path.clone() else {
                        bail!("Saved Maestro customPath backup is missing its value.");
                    };
                    entry.insert("customPath".to_string(), value);
                } else {
                    entry.remove("customPath");
                }
                entry.is_empty()
            };
            changed = true;
            if empty {
                configs.remove(key);
            }
        }
    }
    if !changed {
        return Ok(false);
    }
    let drop_configs = root
        .get("configs")
        .and_then(Value::as_object)
        .is_some_and(Map::is_empty);
    if drop_configs {
        root.as_object_mut()
            .context("Maestro agent config must be a JSON object.")?
            .remove("configs");
    }
    Ok(true)
}

fn priors_from_backups(home: &Path, backups: &[LoadedBackup]) -> Result<[PriorPin; 5]> {
    let mut priors = std::array::from_fn(|_| PriorPin {
        restore: false,
        custom_path: None,
    });
    for backup in backups {
        let configs = backup_configs(backup)?;
        for (index, tool) in ShimTool::ALL.into_iter().enumerate() {
            observe_prior(&mut priors[index], configs.as_ref(), tool, home);
        }
    }
    Ok(priors)
}

fn backup_configs(backup: &LoadedBackup) -> Result<Option<Map<String, Value>>> {
    let Some(body) = backup.body.as_deref() else {
        return Ok(None);
    };
    let value: Value =
        serde_json::from_str(body).context("Maestro config backup is corrupt JSON.")?;
    ensure!(
        value.is_object(),
        "Maestro config backup must be a JSON object."
    );
    match value.get("configs") {
        None => Ok(None),
        Some(configs) => {
            ensure!(
                configs.is_object(),
                "Maestro config backup configs must be a JSON object."
            );
            Ok(configs.as_object().cloned())
        }
    }
}

fn observe_prior(
    prior: &mut PriorPin,
    configs: Option<&Map<String, Value>>,
    tool: ShimTool,
    home: &Path,
) {
    let Some(configs) = configs else {
        *prior = PriorPin {
            restore: false,
            custom_path: None,
        };
        return;
    };
    let key = maestro_tool_type(tool);
    match configs.get(key).and_then(Value::as_object) {
        None => {
            *prior = PriorPin {
                restore: false,
                custom_path: None,
            };
        }
        Some(entry) => {
            let custom = entry.get("customPath").cloned();
            if matches!(&custom, Some(Value::String(raw)) if !raw.is_empty() && is_our_shim(home, tool, raw))
            {
                return;
            }
            *prior = PriorPin {
                restore: custom.is_some(),
                custom_path: custom,
            };
        }
    }
}

fn created_by_trogdor(backups: &[LoadedBackup]) -> bool {
    backups.first().is_some_and(|backup| !backup.existed)
}

fn value_is_empty_object(value: &Value) -> bool {
    value.as_object().is_some_and(Map::is_empty)
}

fn shim_binary(home: &Path, tool: ShimTool) -> PathBuf {
    shim::shims_dir(home).join(tool.binary_name())
}

fn shim_path_string(home: &Path, tool: ShimTool) -> Result<String> {
    shim_binary(home, tool)
        .to_str()
        .map(str::to_string)
        .context("Trogdor shim path must be valid UTF-8.")
}

fn is_our_shim(home: &Path, tool: ShimTool, raw: &str) -> bool {
    let Some(expanded) = expand_home(home, raw) else {
        return false;
    };
    lexical_normalize(&expanded) == lexical_normalize(&shim_binary(home, tool))
}

fn expand_home(home: &Path, raw: &str) -> Option<PathBuf> {
    if raw == "~" {
        return Some(home.to_path_buf());
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return Some(home.join(rest));
    }
    let path = PathBuf::from(raw);
    path.is_absolute().then_some(path)
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn read_config(path: &Path) -> Result<Option<ConfigDoc>> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(meta) => meta,
    };
    ensure!(
        !profiles::is_link(&meta) && meta.is_file(),
        "Maestro agent config must be a regular file, not a symbolic link."
    );
    profiles::reject_symlink_ancestors(path, "Maestro agent config")?;
    let bytes = profiles::read_bounded(path, MAX_MAESTRO_CONFIG_BYTES)?;
    let text = String::from_utf8(bytes).context("Maestro agent config is not valid UTF-8.")?;
    let value: Value =
        serde_json::from_str(&text).context("Maestro agent config is corrupt JSON.")?;
    ensure!(
        value.is_object(),
        "Maestro agent config must be a JSON object."
    );
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o777
    };
    #[cfg(not(unix))]
    let mode = 0o644;
    Ok(Some(ConfigDoc { text, value, mode }))
}

fn load_backups(dir: &Path) -> Result<Vec<LoadedBackup>> {
    let entries = match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
        Ok(meta) => {
            ensure!(
                !profiles::is_link(&meta) && meta.is_dir(),
                "Maestro backup directory must be a real directory."
            );
            profiles::reject_symlink_ancestors(dir, "Maestro backup directory")?;
            fs::read_dir(dir)?
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !(name.starts_with("maestro-agent-configs.") && name.ends_with(".json")) {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "Maestro config backup must be a regular file."
        );
        paths.push(path);
    }
    paths.sort();
    let mut loaded = Vec::with_capacity(paths.len());
    for path in paths {
        loaded.push(read_backup(&path)?);
    }
    Ok(loaded)
}

fn read_backup(path: &Path) -> Result<LoadedBackup> {
    let bytes = profiles::read_bounded(path, MAX_BACKUP_BYTES)?;
    let parsed: MaestroConfigBackup = serde_json::from_slice(&bytes)
        .with_context(|| format!("Maestro config backup {} is corrupt.", path.display()))?;
    ensure!(
        parsed.version == BACKUP_VERSION,
        "Unsupported Maestro config backup version in {}.",
        path.display()
    );
    ensure!(
        parsed.existed == parsed.body.is_some(),
        "Maestro config backup {} does not match its existed flag.",
        path.display()
    );
    Ok(LoadedBackup {
        existed: parsed.existed,
        body: parsed.body,
    })
}

fn write_backup(dir: &Path, existed: bool, body: Option<&str>, now_ms: i64) -> Result<PathBuf> {
    ensure!(
        existed == body.is_some(),
        "Refusing to store a Maestro backup whose body does not match its existed flag."
    );
    let name = format!(
        "maestro-agent-configs.{:016}.{}.json",
        u64::try_from(now_ms.max(0)).unwrap_or(0),
        uuid::Uuid::new_v4()
    );
    let path = dir.join(name);
    let record = MaestroConfigBackup {
        version: BACKUP_VERSION,
        existed,
        body: body.map(str::to_string),
    };
    let mut bytes =
        serde_json::to_vec_pretty(&record).context("Could not encode Maestro config backup.")?;
    bytes.push(b'\n');
    profiles::write_private_new(&path, &bytes)?;
    Ok(path)
}

fn write_config_atomic(path: &Path, bytes: &[u8], _mode: u32) -> Result<()> {
    let parent = path
        .parent()
        .context("Maestro agent config has no parent directory.")?;
    profiles::reject_symlink_ancestors(path, "Maestro agent config")?;
    if let Ok(meta) = fs::symlink_metadata(path) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "Maestro agent config must be a regular file, not a symbolic link."
        );
    }
    let tmp = parent.join(format!(
        ".maestro-agent-configs.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let staged = (|| -> Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(_mode);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = staged {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    if let Ok(meta) = fs::symlink_metadata(path)
        && profiles::is_link(&meta)
    {
        let _ = fs::remove_file(&tmp);
        bail!("Maestro agent config must be a regular file, not a symbolic link.");
    }
    if let Err(error) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(error.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(_mode))?;
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

fn remove_config_file(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(meta) => {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "Maestro agent config must be a regular file, not a symbolic link."
            );
            fs::remove_file(path)?;
            Ok(())
        }
    }
}

fn acquire_maestro_lock(home: &Path) -> Result<File> {
    let dir = maestro_backup_dir(home);
    profiles::private_dir(&dir)?;
    let lock_path = dir.join("maestro-agent-configs.lock");
    if let Ok(meta) = fs::symlink_metadata(&lock_path) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "Maestro config lock must not be a symbolic link."
        );
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(&lock_path)?;
    ensure!(
        file.metadata()?.is_file(),
        "Maestro config lock must be a regular file."
    );
    file.lock_exclusive()?;
    Ok(file)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaestroRouteSource {
    PinnedAgent,
    ProviderDefault,
    #[default]
    NativeProfile,
    Unsupported,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MaestroAgentStats {
    pub total_turns: u64,
    pub turns_24h: u64,
    pub user_turns: u64,
    pub auto_turns: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cache_read_tokens: u64,
    pub total_cost_usd: f64,
    pub avg_duration_ms: u64,
    pub last_turn_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MaestroAgentInfo {
    pub id: String,
    pub name: String,
    pub tool_type: String,
    pub shim_tool: Option<ShimTool>,
    pub cwd: String,
    pub group_id: Option<String>,
    pub group_name: Option<String>,
    pub group_emoji: Option<String>,
    pub bookmarked: bool,
    pub remote: bool,
    pub busy: bool,
    pub in_flight_pid: Option<u32>,
    pub open_tabs: usize,
    pub active_tab_title: Option<String>,
    pub last_activity_at_ms: Option<i64>,
    pub route_source: MaestroRouteSource,
    pub bound_account_key: Option<String>,
    pub bound_account_label: Option<String>,
    pub bound_config_root: Option<PathBuf>,
    pub auto_switch: bool,
    pub shim_turns: u64,
    pub stats: MaestroAgentStats,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MaestroFleetSnapshot {
    pub captured_at_ms: i64,
    pub maestro_installed: bool,
    pub maestro_running: bool,
    pub agents: Vec<MaestroAgentInfo>,
    pub total_configured: usize,
    pub running_count: usize,
    pub active_recent_count: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PendingMaestroSwitchKind {
    SameProviderAccount {
        target: shim::ToolDefault,
    },
    CrossProvider {
        target_tool: ShimTool,
        target_account: shim::ToolDefault,
        convert_context: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingMaestroSwitch {
    pub agent_id: String,
    pub agent_name: String,
    pub from_tool: ShimTool,
    pub from_account_label: String,
    pub kind: PendingMaestroSwitchKind,
    pub reason: String,
    pub queued_at_ms: i64,
    pub auto_triggered: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MaestroSwitchOutcome {
    Applied {
        summary: String,
        cross_provider: bool,
    },
    DeferredBusy {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaestroSwitchHistoryEntry {
    pub at_ms: i64,
    pub agent_id: String,
    pub agent_name: String,
    pub from_tool: String,
    pub from_account: String,
    pub to_tool: String,
    pub to_account: String,
    pub cross_provider: bool,
    pub mode: String,
    pub reason: String,
    pub success: bool,
    pub detail: String,
}

#[derive(Debug, Deserialize)]
struct MaestroGroupEntry {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    emoji: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum MaestroGroupsDoc {
    Wrapped { groups: Vec<MaestroGroupEntry> },
    List(Vec<MaestroGroupEntry>),
}

#[derive(Debug, Deserialize, Default)]
struct SshRemoteConfig {
    #[serde(default)]
    enabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CliAgentEntry {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default, alias = "tool_type")]
    tool_type: String,
    #[serde(default)]
    cwd: String,
    #[serde(default, alias = "group_id")]
    group_id: Option<String>,
    #[serde(default, alias = "group_name")]
    group_name: Option<String>,
    #[serde(default)]
    bookmarked: bool,
    #[serde(default)]
    session_ssh_remote_config: Option<SshRemoteConfig>,
    #[serde(default)]
    remote: bool,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum CliAgentsDoc {
    List(Vec<CliAgentEntry>),
    WrappedAgents { agents: Vec<CliAgentEntry> },
    WrappedSessions { sessions: Vec<CliAgentEntry> },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CliSessionEntry {
    #[serde(default, alias = "agent_id")]
    agent_id: Option<String>,
    #[serde(default, alias = "session_id")]
    session_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    hidden: bool,
    #[serde(default, alias = "created_at")]
    created_at: Option<i64>,
    #[serde(default, alias = "last_activity_at")]
    last_activity_at: Option<i64>,
    #[serde(default, alias = "updated_at")]
    updated_at: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum CliSessionsDoc {
    Wrapped { sessions: Vec<CliSessionEntry> },
    List(Vec<CliSessionEntry>),
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SessionUsageFallback {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    total_cost_usd: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionFileEntry {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default, alias = "tool_type")]
    tool_type: String,
    #[serde(default)]
    cwd: String,
    #[serde(default, alias = "group_id")]
    group_id: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    bookmarked: bool,
    #[serde(default)]
    session_ssh_remote_config: Option<SshRemoteConfig>,
    #[serde(default)]
    active_time_ms: Option<i64>,
    #[serde(default)]
    last_activity_at: Option<i64>,
    #[serde(default)]
    usage_stats: Option<SessionUsageFallback>,
}

#[derive(Debug, Deserialize)]
struct SessionsFileDoc {
    #[serde(default)]
    sessions: Vec<SessionFileEntry>,
}

#[derive(Default)]
struct SessionRuntimeSummary {
    busy: bool,
    open_tabs: usize,
    active_tab_title: Option<String>,
    active_tab_is_primary: bool,
    last_activity_at_ms: Option<i64>,
}

struct DiscoveredAgentRaw {
    id: String,
    name: String,
    tool_type: String,
    cwd: String,
    group_id: Option<String>,
    group_name: Option<String>,
    bookmarked: bool,
    remote: bool,
    fallback_busy: bool,
    fallback_last_activity_ms: Option<i64>,
    fallback_usage: Option<SessionUsageFallback>,
}

fn sanitize_single_line(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    for ch in raw.chars() {
        if shim::is_unsafe_shim_char(ch) {
            if ch.is_control() {
                if !prev_space && !out.is_empty() {
                    out.push(' ');
                }
                prev_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(ch);
            prev_space = false;
        }
        if out.chars().count() >= max_chars {
            break;
        }
    }
    out.trim().to_string()
}

fn is_secret_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '/' | '=' | '~')
}

fn scrub_secrets(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while !rest.is_empty() {
        if rest.len() >= 7 && rest.is_char_boundary(7) && rest[..7].eq_ignore_ascii_case("bearer ")
        {
            let prefix = &rest[..7];
            let after = &rest[7..];
            let ws_len = after
                .find(|c: char| !c.is_ascii_whitespace())
                .unwrap_or(after.len());
            let token_start = &after[ws_len..];
            let tok_len = token_start
                .find(|c: char| !is_secret_token_char(c))
                .unwrap_or(token_start.len());
            if tok_len > 0 {
                out.push_str(prefix);
                out.push_str("[REDACTED]");
                rest = &token_start[tok_len..];
                continue;
            }
        }
        let at_boundary = out
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
        if at_boundary {
            const PREFIXES: &[(&str, usize)] = &[
                ("sk-", 4),
                ("ghp_", 6),
                ("gho_", 6),
                ("ghu_", 6),
                ("ghs_", 6),
                ("ghr_", 6),
                ("github_pat_", 8),
                ("AKIA", 12),
                ("xai-", 4),
                ("AIza", 8),
            ];
            let mut matched = false;
            for &(pfx, min_tail) in PREFIXES {
                if let Some(after) = rest.strip_prefix(pfx) {
                    let tail_len = after
                        .find(|c: char| !is_secret_token_char(c))
                        .unwrap_or(after.len());
                    if tail_len >= min_tail {
                        out.push_str("[REDACTED]");
                        rest = &after[tail_len..];
                        matched = true;
                        break;
                    }
                }
            }
            if matched {
                continue;
            }
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

fn state_is_busy(state: Option<&str>) -> bool {
    state.is_some_and(|s| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "busy" | "running" | "streaming" | "working" | "thinking" | "in_progress" | "active"
        )
    })
}

fn trusted_system_bin_dirs() -> Vec<PathBuf> {
    #[cfg(unix)]
    {
        vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ]
    }
    #[cfg(windows)]
    {
        let mut dirs = Vec::new();
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            dirs.push(PathBuf::from(pf).join("nodejs"));
        }
        if let Some(sys_root) = std::env::var_os("SystemRoot") {
            let root = PathBuf::from(sys_root);
            dirs.push(root.join("System32"));
            dirs.push(root);
        }
        dirs
    }
}

fn has_dot_or_parent_component(path: &Path) -> bool {
    use std::path::Component;
    path.components()
        .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
}

fn is_trogdor_shim_path(dir: &Path) -> bool {
    let mut prev_trogdor = false;
    for comp in dir.components() {
        let s = comp.as_os_str().to_string_lossy();
        if prev_trogdor && s.eq_ignore_ascii_case("shims") {
            return true;
        }
        prev_trogdor = s.eq_ignore_ascii_case(".trogdor");
    }
    false
}

fn is_trusted_maestro_path_dir(dir: &Path) -> bool {
    if !dir.is_absolute() || has_dot_or_parent_component(dir) || is_trogdor_shim_path(dir) {
        return false;
    }
    let Ok(meta) = fs::metadata(dir) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let euid = unsafe { libc::geteuid() };
        let uid = meta.uid();
        if uid != 0 && uid != euid {
            return false;
        }
        let mode = meta.permissions().mode();
        // Always reject world-writable directories (including /tmp, /var/tmp).
        if mode & 0o002 != 0 {
            return false;
        }
        // Reject group-writable directories except macOS system/Homebrew admin-owned
        // bin dirs (e.g. `/opt/homebrew/bin` is `0775` with group `admin` gid 80 / `wheel` gid 0).
        if mode & 0o020 != 0 {
            #[cfg(target_os = "macos")]
            let allowed_admin_group = matches!(meta.gid(), 0 | 80);
            #[cfg(not(target_os = "macos"))]
            let allowed_admin_group = false;
            if !allowed_admin_group {
                return false;
            }
        }
        // Reject directories nested beneath any world-writable ancestor (e.g. /tmp/subdir).
        for ancestor in dir.ancestors().skip(1) {
            let Ok(anc_meta) = fs::metadata(ancestor) else {
                return false;
            };
            if anc_meta.permissions().mode() & 0o002 != 0 {
                return false;
            }
        }
    }
    #[cfg(windows)]
    {
        let temp = std::env::temp_dir();
        if dir.starts_with(&temp) {
            return false;
        }
    }
    true
}

fn find_node_binary_with_paths(
    system_dirs: &[PathBuf],
    ambient_path: Option<&OsStr>,
) -> Option<PathBuf> {
    let is_exec = |p: &Path| -> bool {
        let Ok(meta) = fs::metadata(p) else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            meta.is_file() && meta.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            meta.is_file()
        }
    };

    let name = if cfg!(windows) { "node.exe" } else { "node" };
    // Trusted system locations MUST be searched before ambient PATH.
    for dir in system_dirs {
        if !is_trusted_maestro_path_dir(dir) {
            continue;
        }
        let candidate = dir.join(name);
        if is_exec(&candidate) {
            return Some(candidate);
        }
    }
    if let Some(raw) = ambient_path {
        for dir in std::env::split_paths(raw) {
            if !is_trusted_maestro_path_dir(&dir) {
                continue;
            }
            let candidate = dir.join(name);
            if is_exec(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn find_node_binary() -> Option<PathBuf> {
    let sys_dirs = trusted_system_bin_dirs();
    let ambient = std::env::var_os("PATH");
    find_node_binary_with_paths(&sys_dirs, ambient.as_deref())
}

fn clean_maestro_cli_path_with(
    node_bin: Option<&Path>,
    system_dirs: &[PathBuf],
    ambient_path: Option<&OsStr>,
) -> std::ffi::OsString {
    fn push_trusted(dirs: &mut Vec<PathBuf>, p: PathBuf) {
        if is_trusted_maestro_path_dir(&p) && !dirs.iter().any(|existing| existing == &p) {
            dirs.push(p);
        }
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    for sys_dir in system_dirs {
        push_trusted(&mut dirs, sys_dir.clone());
    }
    #[cfg(unix)]
    for extra_sys in ["/usr/sbin", "/sbin"] {
        push_trusted(&mut dirs, PathBuf::from(extra_sys));
    }
    if let Some(parent) = node_bin.and_then(Path::parent) {
        push_trusted(&mut dirs, parent.to_path_buf());
    }
    if let Some(raw_path) = ambient_path {
        for dir in std::env::split_paths(raw_path) {
            push_trusted(&mut dirs, dir);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

fn clean_maestro_cli_path(node_bin: Option<&Path>) -> std::ffi::OsString {
    let sys_dirs = trusted_system_bin_dirs();
    let ambient = std::env::var_os("PATH");
    clean_maestro_cli_path_with(node_bin, &sys_dirs, ambient.as_deref())
}

fn build_maestro_cli_command(cli_path: &Path, args: &[&str]) -> Result<Command> {
    ensure!(
        cli_path.is_absolute() && !has_dot_or_parent_component(cli_path),
        "Maestro CLI path must be a normalized absolute path: {}.",
        cli_path.display()
    );
    let meta = fs::symlink_metadata(cli_path)
        .with_context(|| format!("Maestro CLI is unavailable at {}.", cli_path.display()))?;
    ensure!(
        !profiles::is_link(&meta) && meta.is_file(),
        "Maestro CLI at {} must be a regular file, not a symbolic link.",
        cli_path.display()
    );
    profiles::reject_symlink_ancestors(cli_path, "Maestro CLI")?;

    let is_js = cli_path
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("js"));
    let (mut cmd, node_path) = if is_js {
        let node = find_node_binary()
            .context("Node.js runtime not found in /opt/homebrew/bin, /usr/local/bin, /usr/bin, or trusted PATH.")?;
        let mut c = Command::new(&node);
        c.arg(cli_path);
        (c, Some(node))
    } else {
        (Command::new(cli_path), None)
    };
    cmd.env_clear();
    for key in [
        "HOME", "USER", "LOGNAME", "TMPDIR", "LANG", "LC_ALL", "LC_CTYPE", "TERM",
    ] {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    cmd.env("PATH", clean_maestro_cli_path(node_path.as_deref()));
    cmd.args(args);
    Ok(cmd)
}

struct CliCommandOutput {
    status_code: Option<i32>,
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

#[cfg(target_os = "windows")]
mod win_job {
    use std::{ffi::c_void, os::windows::io::AsRawHandle, process::Child, ptr};

    type Handle = *mut c_void;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: i32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

    #[repr(C)]
    #[derive(Default)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(job_attributes: *const c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(
            job: Handle,
            info_class: i32,
            info: *const c_void,
            info_len: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn TerminateJobObject(job: Handle, exit_code: u32) -> i32;
        fn CloseHandle(object: Handle) -> i32;
    }

    pub(super) struct WindowsJob(Handle);

    // SAFETY: Win32 Job Object kernel handles are process-wide handles safe to transfer/close across threads.
    unsafe impl Send for WindowsJob {}
    unsafe impl Sync for WindowsJob {}

    impl WindowsJob {
        pub(super) fn assign(child: &Child) -> Option<Self> {
            unsafe {
                let job = CreateJobObjectW(ptr::null(), ptr::null());
                if job.is_null() {
                    return None;
                }
                let mut info = JobObjectExtendedLimitInformation::default();
                info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok_set = SetInformationJobObject(
                    job,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&raw const info).cast::<c_void>(),
                    std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                );
                if ok_set == 0 {
                    let _ = CloseHandle(job);
                    return None;
                }
                let ok_assign = AssignProcessToJobObject(job, child.as_raw_handle() as Handle);
                if ok_assign == 0 {
                    let _ = CloseHandle(job);
                    return None;
                }
                Some(Self(job))
            }
        }

        pub(super) fn terminate(&self) {
            unsafe {
                let _ = TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for WindowsJob {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }
}

struct ChildProcessGuard {
    child: std::process::Child,
    reaped: bool,
    #[cfg(target_os = "windows")]
    job: Option<win_job::WindowsJob>,
}

impl ChildProcessGuard {
    fn new(child: std::process::Child) -> Self {
        #[cfg(target_os = "windows")]
        let job = win_job::WindowsJob::assign(&child);
        Self {
            child,
            reaped: false,
            #[cfg(target_os = "windows")]
            job,
        }
    }

    fn kill_process_group(&self) {
        #[cfg(unix)]
        if let Ok(pgid) = libc::pid_t::try_from(self.child.id())
            && pgid > 1
        {
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        #[cfg(target_os = "windows")]
        if let Some(ref job) = self.job {
            job.terminate();
        }
    }

    fn reap_now(&mut self) {
        self.kill_process_group();
        if !self.reaped {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.reaped = true;
        }
    }
}

impl Drop for ChildProcessGuard {
    fn drop(&mut self) {
        if !self.reaped {
            self.reap_now();
        }
    }
}

fn run_command_bounded(
    mut cmd: Command,
    timeout: Duration,
    max_output_bytes: usize,
) -> Result<CliCommandOutput> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let child = cmd.spawn().context("Could not spawn maestro-cli.")?;
    let mut guard = ChildProcessGuard::new(child);
    let mut stdout_pipe = guard.child.stdout.take();
    let mut stderr_pipe = guard.child.stderr.take();

    let (stdout_tx, stdout_rx) = std::sync::mpsc::channel();
    let (stderr_tx, stderr_rx) = std::sync::mpsc::channel();

    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stdout_pipe {
            let _ = pipe.take(max_output_bytes as u64 + 1).read_to_end(&mut buf);
        }
        let _ = stdout_tx.send(buf);
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stderr_pipe {
            let _ = pipe.take(16 * 1024).read_to_end(&mut buf);
        }
        let _ = stderr_tx.send(buf);
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match guard.child.try_wait()? {
            Some(status) => {
                guard.reaped = true;
                break status;
            }
            None => {
                if Instant::now() >= deadline {
                    guard.reap_now();
                    // Detach reader threads instead of joining: surviving grandchildren in a
                    // separate session holding pipe write ends must never wedge the caller.
                    drop(stdout_handle);
                    drop(stderr_handle);
                    bail!("maestro-cli timed out after {}s.", timeout.as_secs());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    };

    let recv_until = |rx: std::sync::mpsc::Receiver<Vec<u8>>| -> Option<Vec<u8>> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        rx.recv_timeout(remaining).ok()
    };
    let Some(stdout) = recv_until(stdout_rx) else {
        guard.kill_process_group();
        drop(stdout_handle);
        drop(stderr_handle);
        bail!("maestro-cli timed out after {}s.", timeout.as_secs());
    };
    let Some(stderr) = recv_until(stderr_rx) else {
        guard.kill_process_group();
        drop(stdout_handle);
        drop(stderr_handle);
        bail!("maestro-cli timed out after {}s.", timeout.as_secs());
    };
    let _ = stdout_handle.join();
    let _ = stderr_handle.join();
    ensure!(
        stdout.len() <= max_output_bytes,
        "maestro-cli output exceeded size limit."
    );
    Ok(CliCommandOutput {
        status_code: status.code(),
        success: status.success(),
        stdout,
        stderr,
    })
}

fn read_maestro_groups(
    maestro_dir: &Path,
    warnings: &mut Vec<String>,
) -> HashMap<String, (String, Option<String>)> {
    let mut map = HashMap::new();
    let path = maestro_dir.join("maestro-groups.json");
    let meta = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return map,
        Err(e) => {
            warnings.push(format!(
                "Could not inspect maestro-groups.json: {}",
                sanitize_single_line(&e.to_string(), 160)
            ));
            return map;
        }
        Ok(m) => m,
    };
    if profiles::is_link(&meta) || !meta.is_file() {
        warnings.push("Skipped maestro-groups.json because it is not a regular file.".into());
        return map;
    }
    if profiles::reject_symlink_ancestors(&path, "maestro-groups.json").is_err() {
        warnings.push("Skipped maestro-groups.json because it traverses a symlink.".into());
        return map;
    }
    let Ok(bytes) = profiles::read_bounded(&path, MAX_MAESTRO_GROUPS_BYTES) else {
        warnings.push("Could not read maestro-groups.json within size limit.".into());
        return map;
    };
    let parsed: Result<MaestroGroupsDoc, _> = serde_json::from_slice(&bytes);
    match parsed {
        Ok(doc) => {
            let groups = match doc {
                MaestroGroupsDoc::Wrapped { groups } => groups,
                MaestroGroupsDoc::List(groups) => groups,
            };
            for group in groups {
                let gid = sanitize_single_line(&group.id, 80);
                if gid.is_empty() {
                    continue;
                }
                let emoji = group
                    .emoji
                    .map(|e| sanitize_single_line(&e, 16))
                    .filter(|e| !e.is_empty());
                map.insert(gid, (sanitize_single_line(&group.name, 80), emoji));
            }
        }
        Err(_) => {
            warnings.push("maestro-groups.json could not be parsed.".into());
        }
    }
    map
}

fn read_maestro_stats_db(
    maestro_dir: &Path,
    now_ms: i64,
    warnings: &mut Vec<String>,
) -> HashMap<String, MaestroAgentStats> {
    let mut stats = HashMap::new();
    let path = maestro_dir.join("stats.db");
    let meta = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            warnings.push("Maestro stats.db not found; turn telemetry unavailable.".into());
            return stats;
        }
        Err(e) => {
            warnings.push(format!(
                "Could not inspect Maestro stats.db: {}",
                sanitize_single_line(&e.to_string(), 160)
            ));
            return stats;
        }
        Ok(m) => m,
    };
    if profiles::is_link(&meta) || !meta.is_file() {
        warnings.push("Skipped Maestro stats.db because it is not a regular file.".into());
        return stats;
    }
    if profiles::reject_symlink_ancestors(&path, "Maestro stats.db").is_err() {
        warnings.push("Skipped Maestro stats.db because it traverses a symlink.".into());
        return stats;
    }
    let ledger = match crate::crew::connect(&path) {
        Ok(l) => l,
        Err(e) => {
            warnings.push(format!(
                "Could not open private snapshot of Maestro stats.db: {}",
                sanitize_single_line(&e.to_string(), 160)
            ));
            return stats;
        }
    };
    let conn = &ledger.connection;
    let cutoff_24h = now_ms.saturating_sub(24 * 60 * 60 * 1000);
    let sql = "
        SELECT
            session_id,
            COUNT(*) AS total_turns,
            SUM(CASE WHEN start_time >= ?1 THEN 1 ELSE 0 END) AS turns_24h,
            SUM(CASE WHEN source = 'user' THEN 1 ELSE 0 END) AS user_turns,
            SUM(CASE WHEN source = 'auto' THEN 1 ELSE 0 END) AS auto_turns,
            COALESCE(SUM(input_tokens), 0) AS total_input_tokens,
            COALESCE(SUM(output_tokens), 0) AS total_output_tokens,
            COALESCE(SUM(cache_read_tokens), 0) AS total_cache_read_tokens,
            COALESCE(SUM(cost_usd), 0.0) AS total_cost_usd,
            COALESCE(AVG(duration), 0.0) AS avg_duration_ms,
            MAX(start_time) AS last_turn_at_ms
        FROM query_events
        GROUP BY session_id
        ORDER BY MAX(start_time) DESC
        LIMIT 2000
    ";
    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(e) => {
            warnings.push(format!(
                "Could not query Maestro stats.db query_events: {}",
                sanitize_single_line(&e.to_string(), 160)
            ));
            return stats;
        }
    };
    let rows = match stmt.query_map([cutoff_24h], |row| {
        let session_id: String = row.get(0)?;
        let total_turns: i64 = row.get(1)?;
        let turns_24h: i64 = row.get(2)?;
        let user_turns: i64 = row.get(3)?;
        let auto_turns: i64 = row.get(4)?;
        let total_input_tokens: i64 = row.get(5)?;
        let total_output_tokens: i64 = row.get(6)?;
        let total_cache_read_tokens: i64 = row.get(7)?;
        let total_cost_usd: f64 = row.get(8)?;
        let avg_duration_ms: f64 = row.get(9)?;
        let last_turn_at_ms: Option<i64> = row.get(10)?;
        Ok((
            session_id,
            MaestroAgentStats {
                total_turns: u64::try_from(total_turns.max(0)).unwrap_or(0),
                turns_24h: u64::try_from(turns_24h.max(0)).unwrap_or(0),
                user_turns: u64::try_from(user_turns.max(0)).unwrap_or(0),
                auto_turns: u64::try_from(auto_turns.max(0)).unwrap_or(0),
                total_input_tokens: u64::try_from(total_input_tokens.max(0)).unwrap_or(0),
                total_output_tokens: u64::try_from(total_output_tokens.max(0)).unwrap_or(0),
                total_cache_read_tokens: u64::try_from(total_cache_read_tokens.max(0)).unwrap_or(0),
                total_cost_usd: if total_cost_usd.is_finite() && total_cost_usd >= 0.0 {
                    total_cost_usd
                } else {
                    0.0
                },
                avg_duration_ms: if avg_duration_ms.is_finite() && avg_duration_ms >= 0.0 {
                    avg_duration_ms.round() as u64
                } else {
                    0
                },
                last_turn_at_ms,
            },
        ))
    }) {
        Ok(r) => r,
        Err(e) => {
            warnings.push(format!(
                "Could not iterate Maestro stats.db rows: {}",
                sanitize_single_line(&e.to_string(), 160)
            ));
            return stats;
        }
    };
    for row in rows.flatten() {
        stats.insert(row.0, row.1);
    }
    stats
}

fn read_maestro_sessions_fallback(
    maestro_dir: &Path,
    warnings: &mut Vec<String>,
) -> Vec<DiscoveredAgentRaw> {
    let path = maestro_dir.join("maestro-sessions.json");
    let meta = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            warnings.push(format!(
                "Could not inspect maestro-sessions.json: {}",
                sanitize_single_line(&e.to_string(), 160)
            ));
            return Vec::new();
        }
        Ok(m) => m,
    };
    if profiles::is_link(&meta) || !meta.is_file() {
        warnings.push("Skipped maestro-sessions.json because it is not a regular file.".into());
        return Vec::new();
    }
    if profiles::reject_symlink_ancestors(&path, "maestro-sessions.json").is_err() {
        warnings.push("Skipped maestro-sessions.json because it traverses a symlink.".into());
        return Vec::new();
    }
    if meta.len() > MAX_MAESTRO_SESSIONS_BYTES as u64 {
        warnings.push("Skipped maestro-sessions.json because it exceeds the 64 MB limit.".into());
        return Vec::new();
    }
    let file = match profiles::read_file(&path) {
        Ok(f) => f,
        Err(e) => {
            warnings.push(format!(
                "Could not open maestro-sessions.json read-only: {}",
                sanitize_single_line(&e.to_string(), 160)
            ));
            return Vec::new();
        }
    };
    let reader = BufReader::new(file.take(MAX_MAESTRO_SESSIONS_BYTES as u64));
    let parsed: Result<SessionsFileDoc, _> = serde_json::from_reader(reader);
    match parsed {
        Ok(doc) => {
            let mut out = Vec::new();
            let mut skipped_invalid = 0usize;
            let mut truncated = false;
            for s in doc.sessions {
                if shim::validate_maestro_agent_id(&s.id).is_err() {
                    skipped_invalid += 1;
                    continue;
                }
                if out.len() >= shim::MAX_MAESTRO_AGENT_ROUTES {
                    truncated = true;
                    break;
                }
                out.push(DiscoveredAgentRaw {
                    id: s.id,
                    name: s.name,
                    tool_type: sanitize_single_line(&s.tool_type, 40),
                    cwd: s.cwd,
                    group_id: s
                        .group_id
                        .as_deref()
                        .map(|g| sanitize_single_line(g, 80))
                        .filter(|g| !g.is_empty()),
                    group_name: None,
                    bookmarked: s.bookmarked,
                    remote: s.session_ssh_remote_config.is_some_and(|r| r.enabled),
                    fallback_busy: state_is_busy(s.state.as_deref()),
                    fallback_last_activity_ms: s.last_activity_at.or(s.active_time_ms),
                    fallback_usage: s.usage_stats,
                });
            }
            if skipped_invalid > 0 {
                warnings.push(format!(
                    "Skipped {skipped_invalid} Maestro session(s) with invalid agent IDs."
                ));
            }
            if truncated {
                warnings.push(format!(
                    "Capped Maestro fallback fleet discovery at {} agents.",
                    shim::MAX_MAESTRO_AGENT_ROUTES
                ));
            }
            out
        }
        Err(_) => {
            warnings.push("maestro-sessions.json could not be parsed in fallback mode.".into());
            Vec::new()
        }
    }
}

fn parse_maestro_sessions_json(bytes: &[u8]) -> Result<HashMap<String, SessionRuntimeSummary>> {
    let sess_doc: CliSessionsDoc =
        serde_json::from_slice(bytes).context("maestro-cli session list returned invalid JSON.")?;
    let sessions = match sess_doc {
        CliSessionsDoc::Wrapped { sessions } => sessions,
        CliSessionsDoc::List(sessions) => sessions,
    };
    let mut sessions_map: HashMap<String, SessionRuntimeSummary> = HashMap::new();
    for s in sessions {
        let Some(agent_id) = s
            .agent_id
            .or(s.session_id)
            .filter(|id| shim::validate_maestro_agent_id(id).is_ok())
        else {
            continue;
        };
        let summary = sessions_map.entry(agent_id).or_default();
        if !s.hidden {
            summary.open_tabs = summary.open_tabs.saturating_add(1);
        }
        if state_is_busy(s.state.as_deref()) {
            summary.busy = true;
        }
        let ts = s.last_activity_at.or(s.updated_at).or(s.created_at);
        if let Some(t) = ts {
            summary.last_activity_at_ms = Some(
                summary
                    .last_activity_at_ms
                    .map_or(t, |existing| existing.max(t)),
            );
        }
        let title = s
            .name
            .or(s.title)
            .map(|t| sanitize_single_line(&t, 120))
            .filter(|t| !t.is_empty());
        if let Some(title) = title {
            if s.active && !summary.active_tab_is_primary {
                summary.active_tab_title = Some(title);
                summary.active_tab_is_primary = true;
            } else if summary.active_tab_title.is_none() {
                summary.active_tab_title = Some(title);
            }
        }
    }
    Ok(sessions_map)
}

fn fetch_live_maestro_sessions(cli_path: &Path) -> Result<HashMap<String, SessionRuntimeSummary>> {
    let sess_cmd = build_maestro_cli_command(cli_path, &["session", "list", "--json"])?;
    let sess_out = run_command_bounded(
        sess_cmd,
        MAESTRO_FLEET_CLI_TIMEOUT,
        MAX_MAESTRO_DISCOVERY_OUTPUT_BYTES,
    )?;
    ensure!(
        sess_out.success,
        "maestro-cli session list exited with {:?}",
        sess_out.status_code
    );
    parse_maestro_sessions_json(&sess_out.stdout)
}

fn discover_via_maestro_cli(
    cli_path: &Path,
    warnings: &mut Vec<String>,
) -> Result<(
    Vec<DiscoveredAgentRaw>,
    HashMap<String, SessionRuntimeSummary>,
    bool,
)> {
    let agents_cmd = build_maestro_cli_command(cli_path, &["list", "agents", "--json"])?;
    let agents_out = run_command_bounded(
        agents_cmd,
        MAESTRO_FLEET_CLI_TIMEOUT,
        MAX_MAESTRO_DISCOVERY_OUTPUT_BYTES,
    )?;
    ensure!(
        agents_out.success,
        "maestro-cli list agents exited with {:?}",
        agents_out.status_code
    );
    let agents_doc: CliAgentsDoc = serde_json::from_slice(&agents_out.stdout)
        .context("maestro-cli list agents returned invalid JSON.")?;
    let entries = match agents_doc {
        CliAgentsDoc::List(v) => v,
        CliAgentsDoc::WrappedAgents { agents } => agents,
        CliAgentsDoc::WrappedSessions { sessions } => sessions,
    };
    let mut discovered: Vec<DiscoveredAgentRaw> = Vec::new();
    let mut skipped_invalid = 0usize;
    let mut truncated = false;
    for a in entries {
        if shim::validate_maestro_agent_id(&a.id).is_err() {
            skipped_invalid += 1;
            continue;
        }
        if discovered.len() >= shim::MAX_MAESTRO_AGENT_ROUTES {
            truncated = true;
            break;
        }
        discovered.push(DiscoveredAgentRaw {
            id: a.id,
            name: a.name,
            tool_type: sanitize_single_line(&a.tool_type, 40),
            cwd: a.cwd,
            group_id: a
                .group_id
                .as_deref()
                .map(|g| sanitize_single_line(g, 80))
                .filter(|g| !g.is_empty()),
            group_name: a.group_name,
            bookmarked: a.bookmarked,
            remote: a.remote || a.session_ssh_remote_config.is_some_and(|r| r.enabled),
            fallback_busy: false,
            fallback_last_activity_ms: None,
            fallback_usage: None,
        });
    }
    if skipped_invalid > 0 {
        warnings.push(format!(
            "Skipped {skipped_invalid} Maestro agent(s) with invalid agent IDs."
        ));
    }
    if truncated {
        warnings.push(format!(
            "Capped Maestro fleet discovery at {} agents.",
            shim::MAX_MAESTRO_AGENT_ROUTES
        ));
    }

    let (sessions_map, session_state_unconfirmed) = match fetch_live_maestro_sessions(cli_path) {
        Ok(map) => (map, false),
        Err(err) => {
            warnings.push(format!(
                "Could not confirm live Maestro session state ({}); marking agents busy fail-closed.",
                sanitize_single_line(&scrub_secrets(&err.to_string()), 160)
            ));
            (HashMap::new(), true)
        }
    };

    Ok((discovered, sessions_map, session_state_unconfirmed))
}

/// Collect a read-only snapshot of Maestro agents, live session/PID busy state,
/// turn statistics from `stats.db`, and bound Trogdor accounts.
pub fn collect_maestro_fleet(
    home: &Path,
    data_dir: &Path,
    maestro_dir: &Path,
    active_defaults: &shim::ActiveDefaults,
    now_ms: i64,
) -> MaestroFleetSnapshot {
    let cli = default_maestro_cli_path();
    collect_maestro_fleet_with_cli(
        home,
        data_dir,
        maestro_dir,
        cli.as_deref(),
        active_defaults,
        now_ms,
    )
}

/// Testable fleet collector accepting an explicit `maestro-cli` path (`.js` via Node or direct executable).
pub fn collect_maestro_fleet_with_cli(
    home: &Path,
    data_dir: &Path,
    maestro_dir: &Path,
    cli_path: Option<&Path>,
    active_defaults: &shim::ActiveDefaults,
    now_ms: i64,
) -> MaestroFleetSnapshot {
    let mut warnings = Vec::new();
    let maestro_installed = match maestro_dir_state(maestro_dir) {
        Ok(MaestroDir::Present) => true,
        Ok(MaestroDir::Absent) => false,
        Err(e) => {
            warnings.push(format!(
                "Could not inspect Maestro directory: {}",
                sanitize_single_line(&e.to_string(), 160)
            ));
            false
        }
    };

    if !maestro_installed {
        return MaestroFleetSnapshot {
            captured_at_ms: now_ms,
            maestro_installed: false,
            maestro_running: false,
            agents: Vec::new(),
            total_configured: 0,
            running_count: 0,
            active_recent_count: 0,
            warnings,
        };
    }

    let groups = read_maestro_groups(maestro_dir, &mut warnings);

    let (maestro_running, raw_agents, session_summaries, session_state_unconfirmed) = match cli_path
    {
        Some(cli) => match discover_via_maestro_cli(cli, &mut warnings) {
            Ok((agents, sessions, unconfirmed)) => (true, agents, sessions, unconfirmed),
            Err(err) => {
                warnings.push(format!(
                    "Could not confirm live Maestro fleet via CLI ({}); falling back to saved sessions and marking agents busy fail-closed.",
                    sanitize_single_line(&scrub_secrets(&err.to_string()), 160)
                ));
                let fallback = read_maestro_sessions_fallback(maestro_dir, &mut warnings);
                (false, fallback, HashMap::new(), true)
            }
        },
        None => {
            let fallback = read_maestro_sessions_fallback(maestro_dir, &mut warnings);
            (false, fallback, HashMap::new(), false)
        }
    };

    let stats_by_agent = read_maestro_stats_db(maestro_dir, now_ms, &mut warnings);

    let (routes, auto_switch_opt_out) = match shim::read_maestro_agent_routes(data_dir) {
        Ok(Some(r)) => (r.agents, r.auto_switch_opt_out),
        Ok(None) => (
            std::collections::BTreeMap::new(),
            std::collections::BTreeSet::new(),
        ),
        Err(e) => {
            warnings.push(format!(
                "Could not read maestro-agent-routes.json: {}",
                sanitize_single_line(&e.to_string(), 160)
            ));
            (
                std::collections::BTreeMap::new(),
                std::collections::BTreeSet::new(),
            )
        }
    };

    let turns_by_agent: HashMap<String, shim::MaestroTurnRecord> =
        shim::read_maestro_turn_records(data_dir)
            .into_iter()
            .map(|rec| (rec.agent_id.clone(), rec))
            .collect();

    let mut agents = Vec::with_capacity(raw_agents.len());
    for raw in raw_agents {
        let shim_tool = shim_tool_from_maestro_type(&raw.tool_type);
        let group_entry = raw.group_id.as_deref().and_then(|gid| groups.get(gid));
        let group_name = group_entry.map(|(name, _)| name.clone()).or_else(|| {
            raw.group_name
                .as_deref()
                .map(|s| sanitize_single_line(s, 80))
        });
        let group_emoji = group_entry.and_then(|(_, emoji)| emoji.clone());

        let sess = session_summaries.get(&raw.id);
        let turn_rec = turns_by_agent.get(&raw.id);
        let in_flight_pid = turn_rec.and_then(|r| shim::is_turn_pid_alive(r).then_some(r.pid));
        let shim_turns = turn_rec.map_or(0, |r| r.turn_count);
        let maestro_session_busy = sess.map_or(raw.fallback_busy, |s| s.busy);
        let busy = session_state_unconfirmed || maestro_session_busy || in_flight_pid.is_some();

        let mut agent_stats = stats_by_agent.get(&raw.id).cloned().unwrap_or_default();
        if agent_stats.total_turns == 0
            && let Some(usage) = &raw.fallback_usage
        {
            agent_stats.total_input_tokens = usage.input_tokens;
            agent_stats.total_output_tokens = usage.output_tokens;
            agent_stats.total_cache_read_tokens = usage.cache_read_input_tokens;
            if usage.total_cost_usd.is_finite() && usage.total_cost_usd >= 0.0 {
                agent_stats.total_cost_usd = usage.total_cost_usd;
            }
        }

        let last_activity_at_ms = [
            sess.and_then(|s| s.last_activity_at_ms),
            raw.fallback_last_activity_ms,
            agent_stats.last_turn_at_ms,
            turn_rec.map(|r| r.turn_started_at_ms),
        ]
        .into_iter()
        .flatten()
        .max();

        let default_auto_switch = !auto_switch_opt_out.contains(&raw.id);
        let (route_source, bound_account_key, bound_account_label, bound_config_root, auto_switch) =
            match shim_tool {
                None => (MaestroRouteSource::Unsupported, None, None, None, false),
                Some(tool) => {
                    if let Some(route) = routes.get(&raw.id).filter(|r| r.tool == tool) {
                        (
                            MaestroRouteSource::PinnedAgent,
                            Some(route.target.account_key.clone()),
                            Some(route.target.label.clone()),
                            Some(route.target.config_root.clone()),
                            route.auto_switch,
                        )
                    } else if let Some(def) = active_defaults.get(tool) {
                        (
                            MaestroRouteSource::ProviderDefault,
                            Some(def.account_key.clone()),
                            Some(def.label.clone()),
                            Some(def.config_root.clone()),
                            default_auto_switch,
                        )
                    } else if let Some(rec) = turn_rec.filter(|r| r.tool == tool)
                        && (rec.account_key.is_some()
                            || rec.account_label.is_some()
                            || rec.config_root.is_some())
                    {
                        (
                            MaestroRouteSource::NativeProfile,
                            rec.account_key
                                .clone()
                                .or_else(|| Some(format!("native:{}", tool.provider_key()))),
                            rec.account_label
                                .clone()
                                .or_else(|| Some("Native profile".to_string())),
                            rec.config_root
                                .clone()
                                .or_else(|| Some(home.join(tool.native_rel()))),
                            default_auto_switch,
                        )
                    } else {
                        (
                            MaestroRouteSource::NativeProfile,
                            Some(format!("native:{}", tool.provider_key())),
                            Some("Native profile".to_string()),
                            Some(home.join(tool.native_rel())),
                            default_auto_switch,
                        )
                    }
                }
            };

        agents.push(MaestroAgentInfo {
            id: raw.id,
            name: sanitize_single_line(&raw.name, 120),
            tool_type: raw.tool_type,
            shim_tool,
            cwd: sanitize_single_line(&raw.cwd, 512),
            group_id: raw.group_id,
            group_name,
            group_emoji,
            bookmarked: raw.bookmarked,
            remote: raw.remote,
            busy,
            in_flight_pid,
            open_tabs: sess.map_or(0, |s| s.open_tabs),
            active_tab_title: sess.and_then(|s| s.active_tab_title.clone()),
            last_activity_at_ms,
            route_source,
            bound_account_key,
            bound_account_label,
            bound_config_root,
            auto_switch,
            shim_turns,
            stats: agent_stats,
        });
    }

    agents.sort_by(|a, b| {
        b.busy
            .cmp(&a.busy)
            .then_with(|| b.last_activity_at_ms.cmp(&a.last_activity_at_ms))
            .then_with(|| b.bookmarked.cmp(&a.bookmarked))
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.id.cmp(&b.id))
    });

    let total_configured = agents.len();
    let running_count = agents.iter().filter(|a| a.busy).count();
    let recent_cutoff = now_ms.saturating_sub(24 * 60 * 60 * 1000);
    let active_recent_count = agents
        .iter()
        .filter(|a| {
            a.busy
                || a.stats.turns_24h > 0
                || a.last_activity_at_ms.is_some_and(|t| t >= recent_cutoff)
        })
        .count();

    MaestroFleetSnapshot {
        captured_at_ms: now_ms,
        maestro_installed: true,
        maestro_running,
        agents,
        total_configured,
        running_count,
        active_recent_count,
        warnings,
    }
}

fn switch_history_path(data_dir: &Path) -> PathBuf {
    data_dir.join("maestro-switch-history.json")
}

fn switch_history_lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join("maestro-switch-history.lock")
}

fn acquire_switch_history_lock(data_dir: &Path) -> Result<File> {
    profiles::private_dir(data_dir)?;
    let lock_path = switch_history_lock_path(data_dir);
    if let Ok(meta) = fs::symlink_metadata(&lock_path) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "maestro-switch-history.lock must not be a symbolic link."
        );
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(&lock_path)?;
    ensure!(
        file.metadata()?.is_file(),
        "maestro-switch-history.lock must be a regular file."
    );
    file.lock_exclusive()?;
    Ok(file)
}

fn sanitize_switch_history_entry(
    mut entry: MaestroSwitchHistoryEntry,
) -> MaestroSwitchHistoryEntry {
    entry.agent_id = sanitize_single_line(&entry.agent_id, 128);
    entry.agent_name = sanitize_single_line(&entry.agent_name, 120);
    entry.from_tool = sanitize_single_line(&entry.from_tool, 40);
    entry.from_account = sanitize_single_line(&entry.from_account, 120);
    entry.to_tool = sanitize_single_line(&entry.to_tool, 40);
    entry.to_account = sanitize_single_line(&entry.to_account, 120);
    entry.mode = sanitize_single_line(&entry.mode, 32);
    entry.reason = sanitize_single_line(&scrub_secrets(&entry.reason), 240);
    entry.detail = sanitize_single_line(&scrub_secrets(&entry.detail), 400);
    entry
}

/// Read persisted Maestro switch history entries (up to 200). Returns empty if absent/unreadable.
pub fn read_maestro_switch_history(data_dir: &Path) -> Vec<MaestroSwitchHistoryEntry> {
    let path = switch_history_path(data_dir);
    if profiles::reject_symlink_ancestors(&path, "maestro-switch-history.json").is_err() {
        return Vec::new();
    }
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return Vec::new();
    };
    if profiles::is_link(&meta) || !meta.is_file() {
        return Vec::new();
    }
    let Ok(bytes) = profiles::read_bounded(&path, MAX_MAESTRO_SWITCH_HISTORY_BYTES) else {
        return Vec::new();
    };
    let mut entries: Vec<MaestroSwitchHistoryEntry> =
        serde_json::from_slice(&bytes).unwrap_or_default();
    if entries.len() > MAX_MAESTRO_SWITCH_HISTORY {
        let excess = entries.len() - MAX_MAESTRO_SWITCH_HISTORY;
        entries.drain(..excess);
    }
    entries
        .into_iter()
        .map(sanitize_switch_history_entry)
        .collect()
}

/// Atomically append a switch history entry to `maestro-switch-history.json` (mode `0600`, max 200).
pub fn append_maestro_switch_history(
    data_dir: &Path,
    entry: MaestroSwitchHistoryEntry,
) -> Result<Vec<MaestroSwitchHistoryEntry>> {
    let _lock = acquire_switch_history_lock(data_dir)?;
    let dst = switch_history_path(data_dir);
    profiles::reject_symlink_ancestors(&dst, "maestro-switch-history.json")?;
    if let Ok(meta) = fs::symlink_metadata(&dst) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "maestro-switch-history.json must be a regular file."
        );
    }
    let mut entries = read_maestro_switch_history(data_dir);
    entries.push(sanitize_switch_history_entry(entry));
    if entries.len() > MAX_MAESTRO_SWITCH_HISTORY {
        let excess = entries.len() - MAX_MAESTRO_SWITCH_HISTORY;
        entries.drain(..excess);
    }
    let bytes = loop {
        let encoded = serde_json::to_vec_pretty(&entries)?;
        if encoded.len() <= MAX_MAESTRO_SWITCH_HISTORY_BYTES {
            break encoded;
        }
        if entries.len() <= 1 {
            bail!("maestro-switch-history.json exceeds size limit.");
        }
        entries.remove(0);
    };
    let tmp = data_dir.join(format!(
        ".maestro-switch-history.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    profiles::write_private_new(&tmp, &bytes)?;
    if let Err(e) = fs::rename(&tmp, &dst) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(entries)
}

/// Execute a seamless between-turns Maestro agent switch (same-provider route flip or
/// cross-provider `maestro-cli update-agent --convert`). Never interrupts an in-flight turn.
pub fn execute_maestro_agent_switch(
    home: &Path,
    data_dir: &Path,
    maestro_dir: &Path,
    switch: &PendingMaestroSwitch,
    agent_is_busy: bool,
    now_ms: i64,
) -> Result<MaestroSwitchOutcome> {
    let cli = default_maestro_cli_path();
    execute_maestro_agent_switch_with_cli(
        home,
        data_dir,
        maestro_dir,
        cli.as_deref(),
        switch,
        agent_is_busy,
        now_ms,
    )
}

/// Testable between-turns Maestro agent switch accepting an explicit `maestro-cli` path.
/// Match Maestro's quota/rate/usage-limit pause messages strictly so Trogdor never
/// automatically resumes an Auto Run paused on an auth error, permission denial, or crash.
fn is_limit_pause_error(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    [
        "usage limit",
        "rate limit",
        "rate_limited",
        "quota",
        "credit limit",
        "credits exhausted",
        "token limit",
        "limit reached",
        "hit your limit",
        "weekly limit",
        "five hour limit",
        "5-hour limit",
        "too many requests",
        "429",
    ]
    .iter()
    .any(|needle| low.contains(needle))
}

/// If `agent_id` has an active Maestro Auto Run currently paused on a quota/usage limit,
/// unpark it via `maestro-cli resume-auto-run` so the paused playbook immediately transitions
/// onto the newly routed healthy account. Non-limit errors are never auto-resumed.
fn try_resume_limit_paused_auto_run(cli_path: &Path, agent_id: &str) -> bool {
    let Ok(status_cmd) =
        build_maestro_cli_command(cli_path, &["auto-run-status", "-a", agent_id, "--json"])
    else {
        return false;
    };
    let Ok(status_out) = run_command_bounded(
        status_cmd,
        MAESTRO_FLEET_CLI_TIMEOUT,
        MAX_MAESTRO_UPDATE_OUTPUT_BYTES,
    ) else {
        return false;
    };
    if !status_out.success {
        return false;
    }
    let Ok(json_val) = serde_json::from_slice::<Value>(&status_out.stdout) else {
        return false;
    };
    if json_val.get("success").and_then(Value::as_bool) == Some(false) {
        return false;
    }
    let Some(state) = json_val.get("state").and_then(Value::as_object) else {
        return false;
    };
    let is_running = state
        .get("isRunning")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let is_stopping = state
        .get("isStopping")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let error_paused = state
        .get("errorPaused")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let error_msg = state
        .get("errorMessage")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !is_running || is_stopping || !error_paused || !is_limit_pause_error(error_msg) {
        return false;
    }

    let Ok(resume_cmd) =
        build_maestro_cli_command(cli_path, &["resume-auto-run", "-a", agent_id, "--json"])
    else {
        return false;
    };
    let Ok(resume_out) = run_command_bounded(
        resume_cmd,
        MAESTRO_UPDATE_CLI_TIMEOUT,
        MAX_MAESTRO_UPDATE_OUTPUT_BYTES,
    ) else {
        return false;
    };
    if !resume_out.success {
        return false;
    }
    serde_json::from_slice::<Value>(&resume_out.stdout)
        .ok()
        .and_then(|v| v.get("success").and_then(Value::as_bool))
        .unwrap_or(true)
}

/// Resume up to 4 recently active Maestro Auto Runs for `tool` that are currently paused on a
/// quota/usage limit (`errorPaused: true` + `is_limit_pause_error`), skipping any agent that still
/// has an explicit overriding route in `maestro-agent-routes.json`.
/// Called off the UI thread after a provider's system default changes so paused Auto Runs
/// immediately pick up the new account without probing dormant agents.
pub fn resume_limit_paused_auto_runs_for_tool(
    data_dir: &Path,
    tool: ShimTool,
    now_ms: i64,
) -> usize {
    let cli = default_maestro_cli_path();
    resume_limit_paused_auto_runs_for_tool_with_cli(data_dir, cli.as_deref(), tool, now_ms)
}

/// Testable variant accepting an explicit `maestro-cli` path.
pub fn resume_limit_paused_auto_runs_for_tool_with_cli(
    data_dir: &Path,
    cli_path: Option<&Path>,
    tool: ShimTool,
    now_ms: i64,
) -> usize {
    const MAX_AUTO_RUN_RESUME_PROBES: usize = 4;
    const AUTO_TURN_LOOKBACK_MS: i64 = 24 * 60 * 60 * 1_000;
    const RECENT_TURN_LOOKBACK_MS: i64 = 60 * 60 * 1_000;

    let Some(cli) = cli_path.filter(|p| p.is_file()) else {
        return 0;
    };
    let pinned_for_tool: std::collections::BTreeSet<String> =
        shim::read_maestro_agent_routes(data_dir)
            .ok()
            .flatten()
            .map(|r| {
                r.agents
                    .into_iter()
                    .filter(|(_, route)| route.tool == tool)
                    .map(|(id, _)| id)
                    .collect()
            })
            .unwrap_or_default();

    let mut latest_by_parent: HashMap<String, i64> = HashMap::new();
    for rec in shim::read_maestro_turn_records(data_dir) {
        if rec.tool != tool {
            continue;
        }
        let age_ms = now_ms.saturating_sub(rec.turn_started_at_ms);
        let parent_id = shim::maestro_parent_agent_id(&rec.agent_id).unwrap_or(&rec.agent_id);
        let is_auto = rec
            .query_source
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("auto"))
            || shim::maestro_parent_agent_id(&rec.agent_id).is_some();
        let within_window = if is_auto {
            age_ms <= AUTO_TURN_LOOKBACK_MS
        } else {
            age_ms <= RECENT_TURN_LOOKBACK_MS
        };
        if !within_window || pinned_for_tool.contains(parent_id) {
            continue;
        }
        let entry = latest_by_parent
            .entry(parent_id.to_string())
            .or_insert(i64::MIN);
        if rec.turn_started_at_ms > *entry {
            *entry = rec.turn_started_at_ms;
        }
    }

    let mut candidates: Vec<(String, i64)> = latest_by_parent.into_iter().collect();
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut resumed = 0usize;
    for (agent_id, _) in candidates.into_iter().take(MAX_AUTO_RUN_RESUME_PROBES) {
        if try_resume_limit_paused_auto_run(cli, &agent_id) {
            resumed += 1;
        }
    }
    resumed
}

pub fn execute_maestro_agent_switch_with_cli(
    home: &Path,
    data_dir: &Path,
    maestro_dir: &Path,
    cli_path: Option<&Path>,
    switch: &PendingMaestroSwitch,
    agent_is_busy: bool,
    now_ms: i64,
) -> Result<MaestroSwitchOutcome> {
    shim::validate_maestro_agent_id(&switch.agent_id)?;
    let _ = maestro_dir;

    // HARD MID-TURN SAFETY GATE: check BOTH caller busy signal AND direct live turn PID telemetry.
    let live_pid = shim::read_maestro_turn_record(data_dir, &switch.agent_id)
        .filter(shim::is_turn_pid_alive)
        .map(|rec| rec.pid);

    if agent_is_busy || live_pid.is_some() {
        let reason = match (agent_is_busy, live_pid) {
            (_, Some(pid)) => format!(
                "Deferred switch for {}: turn process PID {} is still in flight.",
                sanitize_single_line(&switch.agent_name, 80),
                pid
            ),
            (true, None) => format!(
                "Deferred switch for {}: Maestro reports an active turn in progress.",
                sanitize_single_line(&switch.agent_name, 80)
            ),
            _ => unreachable!(),
        };
        return Ok(MaestroSwitchOutcome::DeferredBusy { reason });
    }

    let mode = if switch.auto_triggered {
        "auto".to_string()
    } else {
        "manual".to_string()
    };
    let clean_name = sanitize_single_line(&switch.agent_name, 120);
    let clean_from = sanitize_single_line(&switch.from_account_label, 120);
    let clean_reason = sanitize_single_line(&scrub_secrets(&switch.reason), 240);

    match &switch.kind {
        PendingMaestroSwitchKind::SameProviderAccount { target } => {
            let recent_turn = shim::read_maestro_turn_record(data_dir, &switch.agent_id);
            let turn_is_recent = recent_turn.as_ref().is_some_and(|rec| {
                now_ms.saturating_sub(rec.turn_started_at_ms) <= 15 * 60 * 1_000
            });
            let turn_is_auto_run = recent_turn
                .as_ref()
                .and_then(|rec| rec.query_source.as_deref())
                .is_some_and(|src| src.eq_ignore_ascii_case("auto"));
            let recent_tab_id = recent_turn.as_ref().and_then(|rec| {
                if !turn_is_recent {
                    return None;
                }
                rec.tab_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|tid| !tid.is_empty() && shim::validate_maestro_agent_id(tid).is_ok())
                    .map(str::to_string)
            });

            shim::set_maestro_agent_route_with_pin_returning_prior(
                data_dir,
                home,
                &switch.agent_id,
                switch.from_tool,
                target.clone(),
                None,
                !switch.auto_triggered,
                now_ms,
            )?;

            // Roll over the active Maestro tab into a fresh session under the new account so
            // existing `--conversation` / `--resume` session IDs bound to the old account home
            // do not strand the tab. For auto-switches, only roll over agents with a recent
            // active tab so switching many dormant agents never triggers a storm of compactions.
            let rollover_target: Option<Option<String>> = if !switch.auto_triggered {
                Some(recent_tab_id)
            } else {
                recent_tab_id.map(Some)
            };
            let mut rollover_note: Option<&'static str> = None;
            if let (Some(cli), Some(maybe_tab)) =
                (cli_path.filter(|p| p.is_file()), rollover_target)
            {
                let argv: Vec<&str> = match maybe_tab.as_deref() {
                    Some(tid) => vec!["tab", "compact", tid, "--background", "--json"],
                    None => vec![
                        "tab",
                        "compact",
                        "active",
                        "--agent",
                        &switch.agent_id,
                        "--background",
                        "--json",
                    ],
                };
                let rolled_over = build_maestro_cli_command(cli, &argv).is_ok_and(|cmd| {
                    run_command_bounded(
                        cmd,
                        MAESTRO_UPDATE_CLI_TIMEOUT,
                        MAX_MAESTRO_UPDATE_OUTPUT_BYTES,
                    )
                    .is_ok_and(|out| out.success)
                });
                rollover_note = Some(if rolled_over {
                    "and rolled over active Maestro tab into a fresh session"
                } else {
                    "for next turn (if an open tab was started on the previous account, run Context -> Compact or open a New Tab in Maestro)"
                });
            }

            let should_check_auto_run =
                !switch.auto_triggered || turn_is_recent || turn_is_auto_run;
            let resumed_auto_run = should_check_auto_run
                && cli_path
                    .filter(|p| p.is_file())
                    .is_some_and(|cli| try_resume_limit_paused_auto_run(cli, &switch.agent_id));
            let auto_run_suffix = if resumed_auto_run {
                " and resumed limit-paused Auto Run"
            } else {
                ""
            };

            let summary = match rollover_note {
                Some(note) => format!(
                    "Switched {} ({}) from {} to {} {note}{auto_run_suffix}.",
                    clean_name,
                    switch.from_tool.display_name(),
                    clean_from,
                    sanitize_single_line(&target.label, 80),
                ),
                None => format!(
                    "Switched {} ({}) from {} to {} for next turn{auto_run_suffix}.",
                    clean_name,
                    switch.from_tool.display_name(),
                    clean_from,
                    sanitize_single_line(&target.label, 80),
                ),
            };
            let _ = append_maestro_switch_history(
                data_dir,
                MaestroSwitchHistoryEntry {
                    at_ms: now_ms,
                    agent_id: switch.agent_id.clone(),
                    agent_name: clean_name,
                    from_tool: switch.from_tool.provider_key().to_string(),
                    from_account: clean_from,
                    to_tool: switch.from_tool.provider_key().to_string(),
                    to_account: sanitize_single_line(&target.label, 80),
                    cross_provider: false,
                    mode,
                    reason: clean_reason,
                    success: true,
                    detail: summary.clone(),
                },
            );
            Ok(MaestroSwitchOutcome::Applied {
                summary,
                cross_provider: false,
            })
        }
        PendingMaestroSwitchKind::CrossProvider {
            target_tool,
            target_account,
            convert_context,
        } => {
            let clean_to = sanitize_single_line(&target_account.label, 80);
            let Some(cli) = cli_path.filter(|p| p.is_file()) else {
                let detail =
                    "Maestro CLI is unavailable for cross-provider conversion.".to_string();
                let _ = append_maestro_switch_history(
                    data_dir,
                    MaestroSwitchHistoryEntry {
                        at_ms: now_ms,
                        agent_id: switch.agent_id.clone(),
                        agent_name: clean_name,
                        from_tool: switch.from_tool.provider_key().to_string(),
                        from_account: clean_from,
                        to_tool: target_tool.provider_key().to_string(),
                        to_account: clean_to,
                        cross_provider: true,
                        mode,
                        reason: clean_reason,
                        success: false,
                        detail: detail.clone(),
                    },
                );
                bail!("{detail}");
            };

            // Fresh fail-closed live session check right before mutating Maestro's provider.
            match fetch_live_maestro_sessions(cli) {
                Ok(sessions) => {
                    if sessions.get(&switch.agent_id).is_some_and(|s| s.busy) {
                        return Ok(MaestroSwitchOutcome::DeferredBusy {
                            reason: format!(
                                "Deferred cross-provider switch for {}: Maestro reports an active turn in progress.",
                                sanitize_single_line(&switch.agent_name, 80)
                            ),
                        });
                    }
                }
                Err(_) => {
                    return Ok(MaestroSwitchOutcome::DeferredBusy {
                        reason: format!(
                            "Deferred cross-provider switch for {}: could not confirm live Maestro session state.",
                            sanitize_single_line(&switch.agent_name, 80)
                        ),
                    });
                }
            }

            // Atomically capture prior route & preserve auto_switch inside the routes lock,
            // pre-writing the destination route so the next turn under the new provider binds immediately.
            let (_routes, prior_route) = shim::set_maestro_agent_route_with_pin_returning_prior(
                data_dir,
                home,
                &switch.agent_id,
                *target_tool,
                target_account.clone(),
                None,
                !switch.auto_triggered,
                now_ms,
            )?;

            let target_type = maestro_tool_type(*target_tool);
            let mut argv: Vec<&str> =
                vec!["update-agent", &switch.agent_id, "--provider", target_type];
            if *convert_context {
                argv.push("--convert");
                argv.push("--accept-translation-limitations");
            }
            argv.push("--json");

            let cli_result = build_maestro_cli_command(cli, &argv).and_then(|cmd| {
                let out = run_command_bounded(
                    cmd,
                    MAESTRO_UPDATE_CLI_TIMEOUT,
                    MAX_MAESTRO_UPDATE_OUTPUT_BYTES,
                )?;
                if !out.success {
                    let stderr_text = String::from_utf8_lossy(&out.stderr);
                    let stdout_text = String::from_utf8_lossy(&out.stdout);
                    let snippet = if !stderr_text.trim().is_empty() {
                        sanitize_single_line(&scrub_secrets(&stderr_text), 200)
                    } else if !stdout_text.trim().is_empty() {
                        sanitize_single_line(&scrub_secrets(&stdout_text), 200)
                    } else {
                        format!("exit status {:?}", out.status_code)
                    };
                    bail!("maestro-cli update-agent failed: {snippet}");
                }
                let json_val: Value = serde_json::from_slice(&out.stdout)
                    .context("maestro-cli update-agent returned invalid JSON.")?;
                let Some(obj) = json_val.as_object() else {
                    bail!("maestro-cli update-agent returned non-object JSON.");
                };
                let failed_flag = obj.get("success").and_then(Value::as_bool) == Some(false);
                let error_field = obj
                    .get("error")
                    .filter(|v| !v.is_null() && v.as_str() != Some(""));
                if failed_flag || error_field.is_some() {
                    let err_msg = error_field
                        .and_then(|v| {
                            v.as_str()
                                .map(str::to_string)
                                .or_else(|| Some(v.to_string()))
                        })
                        .or_else(|| {
                            obj.get("message")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .unwrap_or_else(|| "Maestro rejected update-agent request.".to_string());
                    bail!(
                        "maestro-cli update-agent failed: {}",
                        sanitize_single_line(&scrub_secrets(&err_msg), 200)
                    );
                }
                Ok(())
            });

            if let Err(err) = cli_result {
                // Roll back the pre-written destination route so the agent stays on its prior route.
                let rollback_ts = now_ms.saturating_add(1);
                let rollback_res = match &prior_route {
                    Some(prev) => shim::set_maestro_agent_route_with_pin_returning_prior(
                        data_dir,
                        home,
                        &switch.agent_id,
                        prev.tool,
                        prev.target.clone(),
                        Some(prev.auto_switch),
                        prev.manual_pin,
                        rollback_ts,
                    )
                    .map(|_| ()),
                    None => {
                        shim::clear_maestro_agent_route(data_dir, &switch.agent_id, rollback_ts)
                            .map(|_| ())
                    }
                };

                let base_err = sanitize_single_line(&scrub_secrets(&err.to_string()), 240);
                let detail = match rollback_res {
                    Ok(()) => base_err,
                    Err(rb_err) => sanitize_single_line(
                        &format!(
                            "{base_err} (rollback failed: {}; run `trogdor shims maestro clear-route {}` to recover)",
                            scrub_secrets(&rb_err.to_string()),
                            switch.agent_id
                        ),
                        400,
                    ),
                };
                let _ = append_maestro_switch_history(
                    data_dir,
                    MaestroSwitchHistoryEntry {
                        at_ms: now_ms,
                        agent_id: switch.agent_id.clone(),
                        agent_name: clean_name,
                        from_tool: switch.from_tool.provider_key().to_string(),
                        from_account: clean_from,
                        to_tool: target_tool.provider_key().to_string(),
                        to_account: clean_to,
                        cross_provider: true,
                        mode,
                        reason: clean_reason,
                        success: false,
                        detail: detail.clone(),
                    },
                );
                bail!("{detail}");
            }

            let recent_turn = shim::read_maestro_turn_record(data_dir, &switch.agent_id);
            let should_check_auto_run = !switch.auto_triggered
                || recent_turn.as_ref().is_some_and(|rec| {
                    now_ms.saturating_sub(rec.turn_started_at_ms) <= 15 * 60 * 1_000
                        || rec
                            .query_source
                            .as_deref()
                            .is_some_and(|src| src.eq_ignore_ascii_case("auto"))
                });
            let resumed_auto_run =
                should_check_auto_run && try_resume_limit_paused_auto_run(cli, &switch.agent_id);
            let auto_run_suffix = if resumed_auto_run {
                " and resumed limit-paused Auto Run"
            } else {
                ""
            };

            let summary = format!(
                "Converted {} from {} ({}) to {} ({}) for next turn{auto_run_suffix}.",
                clean_name,
                switch.from_tool.display_name(),
                clean_from,
                target_tool.display_name(),
                clean_to,
            );
            let _ = append_maestro_switch_history(
                data_dir,
                MaestroSwitchHistoryEntry {
                    at_ms: now_ms,
                    agent_id: switch.agent_id.clone(),
                    agent_name: clean_name,
                    from_tool: switch.from_tool.provider_key().to_string(),
                    from_account: clean_from,
                    to_tool: target_tool.provider_key().to_string(),
                    to_account: clean_to,
                    cross_provider: true,
                    mode,
                    reason: clean_reason,
                    success: true,
                    detail: summary.clone(),
                },
            );
            Ok(MaestroSwitchOutcome::Applied {
                summary,
                cross_provider: true,
            })
        }
    }
}

#[cfg(test)]
mod maestro_env_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_custom_env_vars_that_bypass_trogdor_shims_without_storing_values() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let maestro_dir = dir.path().join("maestro");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&maestro_dir).unwrap();
        let cfg = json!({
            "configs": {
                "claude-code": {
                    "customPath": home.join(".trogdor/shims/claude").to_string_lossy(),
                    "customEnvVars": {"CLAUDE_CONFIG_DIR": "/secret/path", "OTHER_VAR": "1"}
                },
                "antigravity": {
                    "customPath": home.join(".trogdor/shims/agy").to_string_lossy(),
                    "customEnvVars": {"HOME": "/tmp/custom-home", "AGY_CONFIG_DIR": ""}
                },
                "codex": {
                    "customPath": home.join(".trogdor/shims/codex").to_string_lossy(),
                    "customEnvVars": {}
                }
            }
        });
        fs::write(
            maestro_dir.join(AGENT_CONFIGS_FILE),
            serde_json::to_vec_pretty(&cfg).unwrap(),
        )
        .unwrap();
        let st = detect_maestro_shim_status(&home, &maestro_dir).unwrap();
        let claude = st
            .tools
            .iter()
            .find(|t| t.tool == ShimTool::Claude)
            .unwrap();
        assert_eq!(claude.env_bypass_vars, vec!["CLAUDE_CONFIG_DIR"]);
        let agy = st
            .tools
            .iter()
            .find(|t| t.tool == ShimTool::Antigravity)
            .unwrap();
        assert_eq!(agy.env_bypass_vars, vec!["HOME"]);
        let codex = st.tools.iter().find(|t| t.tool == ShimTool::Codex).unwrap();
        assert!(codex.env_bypass_vars.is_empty());
    }
}

#[cfg(test)]
mod maestro_rollover_support_tests {
    use super::*;
    use std::io::{self, Cursor};

    struct TrickleReader<R> {
        inner: R,
        step: usize,
    }

    impl<R: Read> Read for TrickleReader<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let cap = buf.len().min(self.step);
            self.inner.read(&mut buf[..cap])
        }
    }

    #[test]
    fn slugs_and_labels_match_contract() {
        assert_eq!(
            MaestroRolloverSupport::NativeHandshake.slug(),
            "native_handshake"
        );
        assert_eq!(
            MaestroRolloverSupport::ShimAliasingFallback.slug(),
            "shim_aliasing_fallback"
        );
        assert_eq!(MaestroRolloverSupport::Unknown.slug(), "unknown");

        assert_eq!(
            MaestroRolloverSupport::NativeHandshake.label(),
            "Native handshake"
        );
        assert_eq!(
            MaestroRolloverSupport::ShimAliasingFallback.label(),
            "Shim aliasing fallback"
        );
        assert_eq!(
            MaestroRolloverSupport::Unknown.label(),
            "Unknown (runtime-detected)"
        );
    }

    #[test]
    fn stream_scanner_handles_chunk_boundaries_trickle_reads_and_exact_cap() {
        let marker = b"MAESTRO_SESSION_ROLLOVER";
        // Marker straddling a 64 KiB chunk boundary (11 bytes before, 13 bytes after).
        let mut payload = vec![b'x'; MAESTRO_CAPABILITY_CHUNK_BYTES - 11];
        payload.extend_from_slice(marker);
        payload.extend_from_slice(b";console.log('ok');");

        assert!(
            stream_contains_any_marker(
                Cursor::new(&payload),
                &MAESTRO_ROLLOVER_MARKERS,
                MAX_MAESTRO_CAPABILITY_SCAN_BYTES,
                MAESTRO_CAPABILITY_CHUNK_BYTES,
            )
            .unwrap()
        );

        // Single-byte trickle reads across the lowercase frame marker.
        let trickle = TrickleReader {
            inner: Cursor::new(b"prefix_maestro_session_rollover_suffix"),
            step: 1,
        };
        assert!(stream_contains_any_marker(trickle, &MAESTRO_ROLLOVER_MARKERS, 1024, 8).unwrap());

        // Marker ending exactly at the byte cap is found; extending 1 byte past cap is not.
        let mut at_cap = vec![b'a'; 100 - marker.len()];
        at_cap.extend_from_slice(marker);
        assert!(
            stream_contains_any_marker(Cursor::new(&at_cap), &MAESTRO_ROLLOVER_MARKERS, 100, 16)
                .unwrap()
        );
        assert!(
            !stream_contains_any_marker(Cursor::new(&at_cap), &MAESTRO_ROLLOVER_MARKERS, 99, 16)
                .unwrap()
        );
    }

    #[test]
    fn probe_handles_markers_manifests_and_missing_or_invalid_paths() {
        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("maestro-cli.js");

        // None & missing & directory -> Unknown
        assert_eq!(
            detect_maestro_rollover_support_at(None),
            MaestroRolloverSupport::Unknown
        );
        assert_eq!(
            detect_maestro_rollover_support_at(Some(&cli)),
            MaestroRolloverSupport::Unknown
        );
        assert_eq!(
            detect_maestro_rollover_support_at(Some(dir.path())),
            MaestroRolloverSupport::Unknown
        );

        // File without marker -> ShimAliasingFallback
        fs::write(&cli, "function buildChildProcessEnv() { return {}; }\n").unwrap();
        assert_eq!(
            detect_maestro_rollover_support_at(Some(&cli)),
            MaestroRolloverSupport::ShimAliasingFallback
        );

        // Sibling trogdor-capabilities.json with false -> still ShimAliasingFallback
        let manifest = dir.path().join(MAESTRO_CAPABILITIES_MANIFEST_FILE);
        fs::write(&manifest, r#"{"MAESTRO_SESSION_ROLLOVER": false}"#).unwrap();
        assert_eq!(
            detect_maestro_rollover_support_at(Some(&cli)),
            MaestroRolloverSupport::ShimAliasingFallback
        );

        // Sibling trogdor-capabilities.json advertising support -> NativeHandshake
        fs::write(&manifest, r#"{"sessionRollover": true}"#).unwrap();
        assert_eq!(
            detect_maestro_rollover_support_at(Some(&cli)),
            MaestroRolloverSupport::NativeHandshake
        );
        fs::remove_file(&manifest).unwrap();

        // Direct env marker straddling 64 KiB chunk boundary -> NativeHandshake
        let mut straddling = vec![b' '; MAESTRO_CAPABILITY_CHUNK_BYTES - 7];
        straddling.extend_from_slice(b"MAESTRO_SESSION_ROLLOVER");
        straddling.extend_from_slice(b"=1;\n");
        fs::write(&cli, &straddling).unwrap();
        assert_eq!(
            detect_maestro_rollover_support_at(Some(&cli)),
            MaestroRolloverSupport::NativeHandshake
        );
    }

    #[cfg(unix)]
    #[test]
    fn probe_rejects_symlinks_and_symlinked_ancestors() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let real_dir = dir.path().join("real");
        fs::create_dir_all(&real_dir).unwrap();
        let real_cli = real_dir.join("maestro-cli.js");
        fs::write(&real_cli, "const flag = 'MAESTRO_SESSION_ROLLOVER';\n").unwrap();

        // Direct symlink to valid file -> Unknown
        let link_cli = dir.path().join("link-cli.js");
        symlink(&real_cli, &link_cli).unwrap();
        assert_eq!(
            detect_maestro_rollover_support_at(Some(&link_cli)),
            MaestroRolloverSupport::Unknown
        );

        // Symlinked ancestor directory -> Unknown
        let link_dir = dir.path().join("link-dir");
        symlink(&real_dir, &link_dir).unwrap();
        assert_eq!(
            detect_maestro_rollover_support_at(Some(&link_dir.join("maestro-cli.js"))),
            MaestroRolloverSupport::Unknown
        );

        // Symlink to /dev/zero -> Unknown (must never hang or read)
        let dev_zero_link = dir.path().join("zero-cli.js");
        symlink(Path::new("/dev/zero"), &dev_zero_link).unwrap();
        assert_eq!(
            detect_maestro_rollover_support_at(Some(&dev_zero_link)),
            MaestroRolloverSupport::Unknown
        );

        // Symlinked sibling capabilities manifest is ignored (fails closed)
        let plain_dir = dir.path().join("plain");
        fs::create_dir_all(&plain_dir).unwrap();
        let plain_cli = plain_dir.join("maestro-cli.js");
        fs::write(&plain_cli, "console.log('old maestro');\n").unwrap();
        let outside_manifest = dir.path().join("outside.json");
        fs::write(&outside_manifest, r#"{"MAESTRO_SESSION_ROLLOVER": true}"#).unwrap();
        symlink(
            &outside_manifest,
            plain_dir.join(MAESTRO_CAPABILITIES_MANIFEST_FILE),
        )
        .unwrap();
        assert_eq!(
            detect_maestro_rollover_support_at(Some(&plain_cli)),
            MaestroRolloverSupport::ShimAliasingFallback
        );
    }

    #[test]
    fn probe_enforces_32_mib_scan_cap_without_oom() {
        let dir = tempfile::tempdir().unwrap();
        let huge = dir.path().join("huge-maestro-cli.js");
        let mut f = File::create(&huge).unwrap();
        let block = vec![b' '; 1024 * 1024];
        for _ in 0..32 {
            f.write_all(&block).unwrap();
        }
        // Marker starts strictly beyond 32 MiB cap.
        f.write_all(b"MAESTRO_SESSION_ROLLOVER").unwrap();
        f.flush().unwrap();
        drop(f);

        assert_eq!(
            detect_maestro_rollover_support_at(Some(&huge)),
            MaestroRolloverSupport::ShimAliasingFallback
        );
    }

    #[cfg(unix)]
    #[test]
    fn build_maestro_cli_command_rejects_symlinks_and_prioritizes_trusted_node_paths() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let local_tmp = Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/tmp");
        fs::create_dir_all(&local_tmp).unwrap();
        let dir = tempfile::tempdir_in(&local_tmp).unwrap();
        let root = dir.path().canonicalize().unwrap();

        let real_dir = root.join("real");
        fs::create_dir_all(&real_dir).unwrap();
        let real_cli = real_dir.join("maestro-cli");
        fs::write(&real_cli, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&real_cli, fs::Permissions::from_mode(0o755)).unwrap();

        assert!(build_maestro_cli_command(&real_cli, &["list", "agents"]).is_ok());

        // Direct symlink to CLI file must fail closed (F-61).
        let link_cli = root.join("link-maestro-cli");
        symlink(&real_cli, &link_cli).unwrap();
        assert!(build_maestro_cli_command(&link_cli, &["list", "agents"]).is_err());

        // Symlinked ancestor directory must fail closed (F-61).
        let link_dir = root.join("link-dir");
        symlink(&real_dir, &link_dir).unwrap();
        assert!(
            build_maestro_cli_command(&link_dir.join("maestro-cli"), &["list", "agents"]).is_err()
        );

        // Relative and `..` traversal paths must fail closed.
        assert!(build_maestro_cli_command(Path::new("relative-cli"), &["list", "agents"]).is_err());
        assert!(
            build_maestro_cli_command(&real_dir.join("../real/maestro-cli"), &["list", "agents"])
                .is_err()
        );

        // Trusted system dirs MUST win over ambient PATH when locating `node`, and untrusted/relative
        // entries MUST be scrubbed from both node lookup and clean_maestro_cli_path (F-61).
        let sys_bin = root.join("sys-bin");
        let ambient_trusted = root.join("nvm-bin");
        let ambient_world_writable = root.join("world-writable-bin");
        let shim_dir = root.join(".trogdor/shims");
        for d in [
            &sys_bin,
            &ambient_trusted,
            &ambient_world_writable,
            &shim_dir,
        ] {
            fs::create_dir_all(d).unwrap();
            fs::set_permissions(d, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::set_permissions(&ambient_world_writable, fs::Permissions::from_mode(0o777)).unwrap();

        for d in [&sys_bin, &ambient_trusted, &ambient_world_writable] {
            let n = d.join("node");
            fs::write(&n, "#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(&n, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let ambient_joined = std::env::join_paths([
            PathBuf::from("relative/bin"),
            PathBuf::from("/tmp"),
            ambient_world_writable.clone(),
            shim_dir.clone(),
            ambient_trusted.clone(),
        ])
        .unwrap();

        // System dir beats ambient PATH even when ambient has an executable `node`.
        let chosen =
            find_node_binary_with_paths(std::slice::from_ref(&sys_bin), Some(&ambient_joined))
                .unwrap();
        assert_eq!(chosen, sys_bin.join("node"));

        // When system dirs do not have `node`, untrusted/relative/world-writable dirs are skipped
        // and only the owned 0755 directory is accepted.
        let empty_sys = root.join("empty-sys");
        fs::create_dir_all(&empty_sys).unwrap();
        fs::set_permissions(&empty_sys, fs::Permissions::from_mode(0o755)).unwrap();
        let fallback =
            find_node_binary_with_paths(std::slice::from_ref(&empty_sys), Some(&ambient_joined))
                .unwrap();
        assert_eq!(fallback, ambient_trusted.join("node"));

        // clean_maestro_cli_path_with places system dirs first and scrubs relative, /tmp, 0777, and .trogdor/shims.
        let cleaned = clean_maestro_cli_path_with(
            Some(&fallback),
            std::slice::from_ref(&sys_bin),
            Some(&ambient_joined),
        );
        let cleaned_dirs: Vec<PathBuf> = std::env::split_paths(&cleaned).collect();
        assert_eq!(cleaned_dirs.first(), Some(&sys_bin));
        assert!(cleaned_dirs.contains(&ambient_trusted));
        assert!(!cleaned_dirs.contains(&PathBuf::from("relative/bin")));
        assert!(!cleaned_dirs.contains(&PathBuf::from("/tmp")));
        assert!(!cleaned_dirs.contains(&ambient_world_writable));
        assert!(!cleaned_dirs.contains(&shim_dir));
    }

    #[cfg(unix)]
    #[test]
    fn run_command_bounded_returns_promptly_when_setsid_grandchild_holds_pipes_open() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("detached.pid");

        // Case 1: Child blocks AND spawns a setsid() grandchild keeping stdout+stderr open.
        let mut cmd1 = Command::new("/usr/bin/python3");
        cmd1.arg("-c").arg(format!(
            r#"import os, time
pid = os.fork()
if pid == 0:
    os.setsid()
    time.sleep(30)
else:
    with open({:?}, "w") as f:
        f.write(str(pid))
    time.sleep(30)
"#,
            pid_file.display().to_string()
        ));

        let start = Instant::now();
        let err = run_command_bounded(cmd1, Duration::from_millis(250), 4096)
            .err()
            .expect("expected timeout error");
        let elapsed = start.elapsed();
        assert!(err.to_string().contains("timed out"));
        assert!(
            elapsed < Duration::from_secs(3),
            "run_command_bounded blocked joining reader threads for {elapsed:?}"
        );
        if let Ok(s) = fs::read_to_string(&pid_file)
            && let Ok(gpid) = s.trim().parse::<i32>()
        {
            unsafe {
                libc::kill(gpid, libc::SIGKILL);
            }
        }

        // Case 2: Child exits 0 immediately while setsid() grandchild keeps stdout+stderr open.
        let pid_file2 = dir.path().join("detached2.pid");
        let mut cmd2 = Command::new("/usr/bin/python3");
        cmd2.arg("-c").arg(format!(
            r#"import os, time
pid = os.fork()
if pid == 0:
    os.setsid()
    time.sleep(30)
else:
    with open({:?}, "w") as f:
        f.write(str(pid))
    os._exit(0)
"#,
            pid_file2.display().to_string()
        ));

        let start2 = Instant::now();
        let err2 = run_command_bounded(cmd2, Duration::from_millis(250), 4096)
            .err()
            .expect("expected pipe-drain timeout error");
        let elapsed2 = start2.elapsed();
        assert!(err2.to_string().contains("timed out"));
        assert!(
            elapsed2 < Duration::from_secs(3),
            "run_command_bounded blocked on post-exit pipe drain for {elapsed2:?}"
        );
        if let Ok(s) = fs::read_to_string(&pid_file2)
            && let Ok(gpid) = s.trim().parse::<i32>()
        {
            unsafe {
                libc::kill(gpid, libc::SIGKILL);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn limit_paused_auto_run_resumes_only_on_quota_limit_errors_and_homebrew_admin_dir_is_trusted()
    {
        use std::os::unix::fs::PermissionsExt;

        assert!(is_limit_pause_error(
            "Usage limit reached. Please wait or check your plan quota."
        ));
        assert!(is_limit_pause_error("HTTP 429 Too Many Requests"));
        assert!(!is_limit_pause_error(
            "Authentication failed: please run /login"
        ));
        assert!(!is_limit_pause_error("Process exited with code 1"));

        #[cfg(target_os = "macos")]
        {
            let hb = Path::new("/opt/homebrew/bin");
            if hb.is_dir() {
                assert!(
                    is_trusted_maestro_path_dir(hb),
                    "standard macOS Homebrew /opt/homebrew/bin (0775 admin) must be trusted"
                );
            }
        }

        let local_tmp = Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/tmp");
        fs::create_dir_all(&local_tmp).unwrap();
        let dir = tempfile::tempdir_in(&local_tmp).unwrap();
        let root = dir.path().canonicalize().unwrap();
        let log_file = root.join("calls.log");
        let status_file = root.join("status.json");
        let fake_cli = root.join("maestro-cli");
        fs::write(
            &fake_cli,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$1\" in\n  auto-run-status) cat '{}' ;;\n  resume-auto-run) printf '{{\"success\":true}}\\n' ;;\n  *) printf '{{\"success\":true}}\\n' ;;\nesac\n",
                log_file.display(),
                status_file.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&fake_cli, fs::Permissions::from_mode(0o755)).unwrap();

        // 1. Quota-paused Auto Run -> MUST resume.
        fs::write(
            &status_file,
            r#"{"success":true,"running":true,"state":{"isRunning":true,"isStopping":false,"errorPaused":true,"errorMessage":"Usage limit reached. Please wait or check your plan quota."}}"#,
        )
        .unwrap();
        assert!(try_resume_limit_paused_auto_run(&fake_cli, "agent-codex-1"));
        let log1 = fs::read_to_string(&log_file).unwrap();
        assert!(log1.contains("resume-auto-run -a agent-codex-1 --json"));

        // 2. Auth-error paused Auto Run -> MUST NOT auto-resume.
        fs::write(&log_file, "").unwrap();
        fs::write(
            &status_file,
            r#"{"success":true,"running":true,"state":{"isRunning":true,"isStopping":false,"errorPaused":true,"errorMessage":"Not logged in · Please run /login"}}"#,
        )
        .unwrap();
        assert!(!try_resume_limit_paused_auto_run(
            &fake_cli,
            "agent-codex-2"
        ));
        let log2 = fs::read_to_string(&log_file).unwrap();
        assert!(!log2.contains("resume-auto-run"));

        // 3. Running without error pause -> MUST NOT auto-resume.
        fs::write(&log_file, "").unwrap();
        fs::write(
            &status_file,
            r#"{"success":true,"running":true,"state":{"isRunning":true,"isStopping":false,"errorPaused":false}}"#,
        )
        .unwrap();
        assert!(!try_resume_limit_paused_auto_run(
            &fake_cli,
            "agent-codex-3"
        ));
        let log3 = fs::read_to_string(&log_file).unwrap();
        assert!(!log3.contains("resume-auto-run"));
    }
}
