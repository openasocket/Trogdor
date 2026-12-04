//! Maestro shim integration. The read-only contract below is the only pin
//! `enable_maestro_shims` / `disable_maestro_shims` may write.
//!
//! Writes are limited to `configs[<toolType>].customPath` in
//! `maestro-agent-configs.json`. Gemini's toolType is `gemini-cli` (there is
//! no `gemini` key). Each mutation saves a mode `0600` pre-edit backup under
//! the Trogdor data directory's `maestro-backups/`, then replaces the config
//! with a temp file, `fsync`, and `rename` while holding an exclusive lock in
//! that backup directory. This module never restarts Maestro, never signals a
//! running PID, and never opens `maestro-sessions.json` or
//! `maestro-settings.json`.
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
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Component, Path, PathBuf},
};

pub const AGENT_CONFIGS_FILE: &str = "maestro-agent-configs.json";
pub const MAX_MAESTRO_CONFIG_BYTES: usize = 1024 * 1024;
const BACKUP_VERSION: u32 = 1;
const MAX_BACKUP_BYTES: usize = MAX_MAESTRO_CONFIG_BYTES * 2 + 4096;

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
