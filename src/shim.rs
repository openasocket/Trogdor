//! System-wide CLI default switching (`trogdor shim`), reversible PATH shim installer,
//! and in-memory Drain-then-Flip state machine (`INV-SHIM-01..06`).
//!
//! Hot-path `trogdor shim <tool> -- [args...]` never opens SQLite and never mutates Crew
//! files or OS Keychain entries. Already-running CLI processes stay pinned to their
//! concrete profile paths; only newly launched invocations read `active-defaults.json`.

use crate::{handoff::antigravity_uses_file_token_storage, model::validate_id, profiles};
use anyhow::{Context, Result, bail, ensure};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub const SCHEMA_VERSION: u32 = 1;
pub const MAX_DEFAULTS_BYTES: usize = 16 * 1024;
pub const MAESTRO_ROUTES_VERSION: u32 = 1;
pub const MAX_MAESTRO_ROUTES_BYTES: usize = 256 * 1024;
pub const MAX_MAESTRO_AGENT_ROUTES: usize = 512;
pub const MAESTRO_SESSION_ALIASES_VERSION: u32 = 1;
pub const MAX_MAESTRO_SESSION_ALIASES: usize = 512;
pub const MAX_MAESTRO_SESSION_ALIASES_BYTES: usize = 256 * 1024;
const MAX_PROXY_JSON_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_MAESTRO_TURN_BYTES: usize = 16 * 1024;
pub const MAX_RC_BYTES: usize = 1024 * 1024;
pub const SHIM_MAGIC_HEADER: &str = "# trogdor-shim-v1:";
pub const MAX_SHIM_DEPTH: u8 = 16;
pub const RC_MARKER_START: &str = "# >>> trogdor shims >>>";
pub const RC_MARKER_END: &str = "# <<< trogdor shims <<<";

pub const REQUIRED_IDLE_TICKS: u8 = 2;
pub const MIN_IDLE_COOLDOWN_MS: i64 = 10_000;

/// The 5 cloud-quota CLIs supported by system-wide `trogdor shim` switching.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "snake_case")]
pub enum ShimTool {
    #[value(alias = "agy")]
    Antigravity,
    Claude,
    Codex,
    Grok,
    Gemini,
}

impl ShimTool {
    pub const ALL: [Self; 5] = [
        Self::Antigravity,
        Self::Claude,
        Self::Codex,
        Self::Grok,
        Self::Gemini,
    ];

    pub fn binary_name(self) -> &'static str {
        match self {
            Self::Antigravity => "agy",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Grok => "grok",
            Self::Gemini => "gemini",
        }
    }

    pub fn provider_key(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Grok => "grok",
            Self::Gemini => "gemini",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Antigravity => "Antigravity",
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Grok => "Grok",
            Self::Gemini => "Gemini",
        }
    }

    pub fn native_rel(self) -> &'static str {
        match self {
            Self::Antigravity => ".gemini/antigravity-cli",
            Self::Claude => ".claude",
            Self::Codex => ".codex",
            Self::Grok => ".grok",
            Self::Gemini => ".gemini",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "antigravity" | "agy" => Some(Self::Antigravity),
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "grok" => Some(Self::Grok),
            "gemini" => Some(Self::Gemini),
            _ => None,
        }
    }

    pub fn env_home_from_config_root(self, config_root: &Path) -> PathBuf {
        match self {
            Self::Claude | Self::Codex => config_root.to_path_buf(),
            Self::Antigravity => config_root
                .parent()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
                .unwrap_or_else(|| config_root.to_path_buf()),
            Self::Grok | Self::Gemini => config_root
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| config_root.to_path_buf()),
        }
    }
}

impl std::fmt::Display for ShimTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.binary_name())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveDefaults {
    pub version: u32,
    pub updated_at_ms: i64,
    /// Keyed by `ShimTool::provider_key()`.
    pub tools: BTreeMap<String, ToolDefault>,
}

impl ActiveDefaults {
    pub fn empty(now_ms: i64) -> Self {
        Self {
            version: SCHEMA_VERSION,
            updated_at_ms: now_ms,
            tools: BTreeMap::new(),
        }
    }

    pub fn get(&self, tool: ShimTool) -> Option<&ToolDefault> {
        self.tools.get(tool.provider_key())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolDefault {
    pub account_key: String,
    pub label: String,
    pub env_home: PathBuf,
    pub config_root: PathBuf,
    pub set_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathResolutionState {
    Shimmed,
    Shadowed(PathBuf),
    NotInstalled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MasterShimState {
    Active,
    /// The managed shell profiles are ready; the inherited process PATH is older or different.
    /// This is configuration evidence, not proof that another shell has loaded the profiles.
    ShellConfigured,
    NeedsPath,
    NotInstalled,
}

#[derive(Debug, Clone)]
pub struct ToolShimStatus {
    pub tool: ShimTool,
    pub shim_installed: bool,
    pub path_state: PathResolutionState,
    pub real_binary: Option<PathBuf>,
    pub default: Option<ToolDefault>,
}

#[derive(Debug, Clone)]
pub struct ShimSystemStatus {
    pub master: MasterShimState,
    pub shims_dir: PathBuf,
    pub path_snippet: String,
    pub reload_snippet: String,
    pub defaults: ActiveDefaults,
    pub defaults_error: Option<String>,
    pub path_diagnostic: Option<String>,
    pub tools: Vec<ToolShimStatus>,
}

#[derive(Debug, Clone)]
pub struct InstallReport {
    pub shims_dir: PathBuf,
    pub shims_written: Vec<PathBuf>,
    pub rc_updated: Vec<PathBuf>,
    pub rc_skipped_symlinks: Vec<PathBuf>,
    pub path_snippet: String,
}

#[derive(Debug, Clone)]
pub struct UninstallReport {
    pub shims_removed: Vec<PathBuf>,
    pub rc_updated: Vec<PathBuf>,
    pub rc_skipped_symlinks: Vec<PathBuf>,
}

#[cfg(unix)]
fn unix_os_home_dir_with_buf(initial_cap: usize, max_cap: usize) -> Option<PathBuf> {
    use std::ffi::CStr;
    use std::os::unix::ffi::OsStrExt;

    let uid = unsafe { libc::geteuid() };
    let mut cap = initial_cap.max(1);
    while cap <= max_cap {
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::zeroed();
        let mut buf = vec![0u8; cap];
        let mut res: *mut libc::passwd = std::ptr::null_mut();
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut res,
            )
        };
        if rc == 0 {
            if res.is_null() {
                return None;
            }
            let dir_ptr = unsafe { (*res).pw_dir };
            if dir_ptr.is_null() {
                return None;
            }
            let bytes = unsafe { CStr::from_ptr(dir_ptr) }.to_bytes();
            if bytes.is_empty() {
                return None;
            }
            let p = PathBuf::from(OsStr::from_bytes(bytes));
            return p.is_absolute().then_some(p);
        }
        if rc == libc::ERANGE {
            let next = cap.checked_mul(2)?;
            if next > max_cap {
                return None;
            }
            cap = next;
            continue;
        }
        return None;
    }
    None
}

/// Resolve the real OS user home directory ignoring caller-overridden `$HOME` on Unix (`getpwuid_r`).
/// On Unix, grows the buffer exponentially on `ERANGE` up to `1 MiB` and returns `None` on failure
/// rather than falling back to `$HOME`-trusting `BaseDirs::new()`.
pub fn os_home_dir() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        unix_os_home_dir_with_buf(4096, 1024 * 1024)
    }
    #[cfg(not(unix))]
    {
        directories_next::BaseDirs::new().map(|d| d.home_dir().to_path_buf())
    }
}

/// Resolve Trogdor's platform data directory anchored strictly to `home` without reading
/// ambient `$HOME` or `$XDG_DATA_HOME`.
pub fn data_dir_for_os_home(home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home.join("Library/Application Support/dev.Trogdor.Trogdor")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        home.join(".local/share/trogdor")
    }
    #[cfg(not(unix))]
    {
        crate::maestro::trogdor_data_dir(home)
    }
}

/// Resolve Trogdor's default data directory anchored to `os_home_dir()` so untrusted `$HOME`
/// or `$XDG_DATA_HOME` overrides cannot redirect `active-defaults.json` or Maestro route stores.
pub fn default_data_dir_from_os_home() -> Result<PathBuf> {
    #[cfg(unix)]
    {
        let home = os_home_dir()
            .context("Cannot find your OS home directory from passwd entry. Pass --data-dir.")?;
        Ok(data_dir_for_os_home(&home))
    }
    #[cfg(not(unix))]
    {
        if let Some(home) = os_home_dir() {
            return Ok(data_dir_for_os_home(&home));
        }
        profiles::default_data_dir()
    }
}

pub fn defaults_path(data_dir: &Path) -> PathBuf {
    data_dir.join("active-defaults.json")
}

fn defaults_lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join("active-defaults.lock")
}

pub fn maestro_agent_routes_path(data_dir: &Path) -> PathBuf {
    data_dir.join("maestro-agent-routes.json")
}

fn maestro_agent_routes_lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join("maestro-agent-routes.lock")
}

pub fn maestro_session_aliases_path(data_dir: &Path) -> PathBuf {
    data_dir.join("maestro-session-aliases.json")
}

fn maestro_session_aliases_lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join("maestro-session-aliases.lock")
}

pub fn maestro_turns_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("maestro-turns")
}

fn maestro_turns_lock_path(turns_dir: &Path) -> PathBuf {
    turns_dir.join(".turns.lock")
}

pub fn shims_dir(home: &Path) -> PathBuf {
    home.join(".trogdor").join("shims")
}

/// Fail unless `~/.trogdor/shims` contains all five Trogdor-authored shim binaries.
/// Maestro integration calls this before it rewrites any provider `customPath`.
pub fn require_installed_shims(home: &Path) -> Result<PathBuf> {
    let dir = shims_dir(home);
    let ready = match fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
        Ok(meta) => {
            profiles::reject_symlink_ancestors(&dir, "Trogdor shims directory")?;
            !profiles::is_link(&meta)
                && meta.is_dir()
                && ShimTool::ALL
                    .iter()
                    .all(|tool| shim_binary_installed(&dir, *tool))
        }
    };
    ensure!(
        ready,
        "Trogdor shims are not installed in {}. Run `trogdor shims install` before connecting Maestro.",
        dir.display()
    );
    Ok(dir)
}

fn shim_binary_installed(dir: &Path, tool: ShimTool) -> bool {
    let path = dir.join(tool.binary_name());
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return false;
    };
    !profiles::is_link(&meta)
        && meta.is_file()
        && is_executable_file(&path)
        && file_has_shim_magic(&path)
}

pub fn path_export_snippet() -> String {
    r#"export PATH="$HOME/.trogdor/shims:$PATH""#.to_string()
}

pub fn shell_reload_snippet() -> String {
    #[cfg(unix)]
    let shell_kind = allowlisted_interactive_shell().map(|(_, k)| k);
    #[cfg(not(unix))]
    let shell_kind: Option<ShellKind> = None;

    if cfg!(target_os = "macos") {
        if matches!(shell_kind, Some(ShellKind::Bash)) {
            "source ~/.bash_profile".to_string()
        } else {
            "source ~/.zshrc".to_string()
        }
    } else if matches!(shell_kind, Some(ShellKind::Zsh)) {
        "source ~/.zshrc".to_string()
    } else {
        "source ~/.bashrc".to_string()
    }
}

/// Compute the shell reload command matching the first actual non-symlink RC file targeted under `home`
/// (falling back to the primary target or `shell_reload_snippet()`), so symlinked primary dotfiles
/// and Linux `~/.zshrc`-only setups always point to the real updated profile.
pub fn shell_reload_snippet_for_home(home: &Path) -> String {
    let targets = default_rc_targets(home);
    let chosen = targets
        .iter()
        .find(|p| fs::symlink_metadata(p).is_ok_and(|m| !profiles::is_link(&m) && m.is_file()))
        .or_else(|| targets.first());
    chosen
        .and_then(|p| p.file_name())
        .and_then(OsStr::to_str)
        .filter(|name| name.starts_with('.'))
        .map(|name| format!("source ~/{name}"))
        .unwrap_or_else(shell_reload_snippet)
}

pub fn default_rc_targets(home: &Path) -> Vec<PathBuf> {
    #[cfg(unix)]
    let shell_kind = allowlisted_interactive_shell().map(|(_, k)| k);
    #[cfg(not(unix))]
    let shell_kind: Option<ShellKind> = None;

    let has_entry = |p: &Path| fs::symlink_metadata(p).is_ok();

    if cfg!(target_os = "macos") {
        if matches!(shell_kind, Some(ShellKind::Bash)) {
            let mut out = vec![home.join(".bash_profile")];
            let bashrc = home.join(".bashrc");
            if has_entry(&bashrc) {
                out.push(bashrc);
            }
            out
        } else {
            let mut out = vec![home.join(".zshrc")];
            let zprofile = home.join(".zprofile");
            if has_entry(&zprofile) {
                out.push(zprofile);
            }
            out
        }
    } else if matches!(shell_kind, Some(ShellKind::Zsh)) {
        let mut out = vec![home.join(".zshrc")];
        let zprofile = home.join(".zprofile");
        if has_entry(&zprofile) {
            out.push(zprofile);
        }
        out
    } else {
        let mut out = Vec::new();
        for name in [".bashrc", ".zshrc"] {
            let p = home.join(name);
            if has_entry(&p) {
                out.push(p);
            }
        }
        if out.is_empty() {
            out.push(home.join(".bashrc"));
        }
        out
    }
}

/// Reject ASCII/Unicode control characters and Unicode bidirectional formatting overrides/isolates.
pub(crate) fn is_unsafe_shim_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{061C}'
                | '\u{FEFF}'
        )
}

fn clean_label(raw: &str, max_chars: usize) -> Result<String> {
    let clean: String = raw
        .chars()
        .filter(|c| !is_unsafe_shim_char(*c))
        .take(max_chars)
        .collect();
    let trimmed = clean.trim().to_string();
    ensure!(
        !trimmed.is_empty() && trimmed.len() <= 256,
        "Invalid account label."
    );
    Ok(trimmed)
}

fn validate_strict_label(label: &str) -> Result<()> {
    let trimmed = label.trim();
    ensure!(
        !trimmed.is_empty()
            && trimmed.len() <= 256
            && trimmed.chars().count() <= 80
            && !label.chars().any(is_unsafe_shim_char),
        "Invalid account label."
    );
    Ok(())
}

fn validate_account_key(key: &str) -> Result<()> {
    ensure!(
        !key.is_empty()
            && key.len() <= 160
            && !key.chars().any(is_unsafe_shim_char)
            && !key.contains(".."),
        "Invalid account key."
    );
    Ok(())
}

fn is_single_direct_child_under(path: &Path, parent: &Path) -> bool {
    path.parent() == Some(parent)
        && path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| !name.is_empty() && name != "." && name != "..")
}

fn is_store_profile_dir(path: &Path, store_profiles_canon: Option<&Path>) -> bool {
    let Some(profiles_dir) = store_profiles_canon else {
        return false;
    };
    path.parent() == Some(profiles_dir)
        && path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|id| validate_id(id).is_ok())
}

/// Validate `INV-SHIM-01` (no symlinks) and `INV-SHIM-02` (strict allowed root containment +
/// structural pairing between `env_home` and `config_root`).
pub fn validate_tool_default(
    data_dir: &Path,
    home: &Path,
    tool: ShimTool,
    entry: &ToolDefault,
) -> Result<(PathBuf, PathBuf)> {
    validate_account_key(&entry.account_key)?;
    validate_strict_label(&entry.label)?;
    ensure!(
        entry.env_home.is_absolute() && entry.config_root.is_absolute(),
        "Destination profile paths must be absolute."
    );
    profiles::reject_symlink_ancestors(&entry.env_home, "Destination env_home")?;
    profiles::reject_symlink_ancestors(&entry.config_root, "Destination config_root")?;

    let env_meta = fs::symlink_metadata(&entry.env_home)
        .context("Destination profile home directory does not exist.")?;
    ensure!(
        !profiles::is_link(&env_meta) && env_meta.is_dir(),
        "Destination env_home must be a real directory."
    );
    let cfg_meta = fs::symlink_metadata(&entry.config_root)
        .context("Destination profile config directory does not exist.")?;
    ensure!(
        !profiles::is_link(&cfg_meta) && cfg_meta.is_dir(),
        "Destination config_root must be a real directory."
    );

    let env_canon = entry
        .env_home
        .canonicalize()
        .context("Destination profile home directory is unavailable.")?;
    let cfg_canon = entry
        .config_root
        .canonicalize()
        .context("Destination profile config directory is unavailable.")?;
    let home_canon = home
        .canonicalize()
        .context("User home directory is unavailable.")?;
    let store_profiles_canon = data_dir.join("profiles").canonicalize().ok();
    let crew_homes_canon = home_canon.join(".crew-homes");

    match tool {
        ShimTool::Claude | ShimTool::Codex => {
            ensure!(
                env_canon == cfg_canon,
                "For {}, env_home and config_root must be identical.",
                tool.display_name()
            );
            let native_dir = home_canon.join(tool.native_rel());
            let prefix = format!(".{}-", tool.provider_key());
            let allowed = env_canon == native_dir
                || (env_canon.parent() == Some(home_canon.as_path())
                    && env_canon
                        .file_name()
                        .and_then(OsStr::to_str)
                        .is_some_and(|n| n.starts_with(&prefix) && n.len() > prefix.len()))
                || is_store_profile_dir(&env_canon, store_profiles_canon.as_deref());
            ensure!(
                allowed,
                "Destination profile path is outside allowed {} directories.",
                tool.display_name()
            );
        }
        ShimTool::Antigravity | ShimTool::Grok | ShimTool::Gemini => {
            let allowed_home = env_canon == home_canon
                || is_single_direct_child_under(&env_canon, &crew_homes_canon)
                || is_store_profile_dir(&env_canon, store_profiles_canon.as_deref());
            ensure!(
                allowed_home,
                "Destination home path is outside allowed {} profile roots.",
                tool.display_name()
            );
            let expected_cfg = env_canon.join(tool.native_rel());
            ensure!(
                cfg_canon == expected_cfg,
                "Destination config_root does not match {} layout under env_home.",
                tool.display_name()
            );
        }
    }

    Ok((env_canon, cfg_canon))
}

fn has_parent_dir_component(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
}

fn is_safe_single_profile_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.chars().any(|c| c.is_control())
}

/// Strictly-validated directory initializer used ONLY by explicit Launch CLI / Launch Desktop
/// recovery when an allowed profile folder was removed (e.g. after `reset-system`).
/// Never called by routing, default switching, or `exec_shim` — those fail closed.
pub(crate) fn ensure_and_validate_launch_target(
    data_dir: &Path,
    home: &Path,
    tool: ShimTool,
    entry: &ToolDefault,
) -> Result<(PathBuf, PathBuf)> {
    validate_account_key(&entry.account_key)?;
    validate_strict_label(&entry.label)?;
    ensure!(
        entry.env_home.is_absolute() && entry.config_root.is_absolute(),
        "Destination profile paths must be absolute."
    );
    ensure!(
        !has_parent_dir_component(&entry.env_home) && !has_parent_dir_component(&entry.config_root),
        "Destination profile paths must not traverse parent directories."
    );
    profiles::reject_symlink_ancestors(&entry.env_home, "Destination env_home")?;
    profiles::reject_symlink_ancestors(&entry.config_root, "Destination config_root")?;

    let env_missing = match fs::symlink_metadata(&entry.env_home) {
        Ok(_) => false,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(err) => {
            return Err(err).context("Destination profile home directory is unavailable.");
        }
    };
    let cfg_missing = match fs::symlink_metadata(&entry.config_root) {
        Ok(_) => false,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(err) => {
            return Err(err).context("Destination profile config directory is unavailable.");
        }
    };

    if env_missing || cfg_missing {
        let home_canon = home
            .canonicalize()
            .context("User home directory is unavailable.")?;
        let data_canon = data_dir.canonicalize().ok();
        let store_profiles_base = data_canon.as_ref().map(|d| d.join("profiles"));

        // Normalize lexical path prefix against canonicalized home/data_dir if the non-canonical
        // alias (e.g. /var -> /private/var on macOS) was passed.
        let normalize_under = |p: &Path| -> PathBuf {
            if let Ok(rel) = p.strip_prefix(home) {
                return home_canon.join(rel);
            }
            if let (Some(dc), Ok(rel)) = (data_canon.as_ref(), p.strip_prefix(data_dir)) {
                return dc.join(rel);
            }
            p.to_path_buf()
        };
        let env_norm = normalize_under(&entry.env_home);
        let cfg_norm = normalize_under(&entry.config_root);

        let is_allowed_store_profile = |candidate: &Path| -> bool {
            let Some(base) = store_profiles_base.as_ref() else {
                return false;
            };
            let Ok(rel) = candidate.strip_prefix(base) else {
                return false;
            };
            let comps: Vec<&OsStr> = rel
                .components()
                .filter_map(|c| match c {
                    std::path::Component::Normal(s) => Some(s),
                    _ => None,
                })
                .collect();
            (comps.len() == 1 && comps[0].to_str().is_some_and(is_safe_single_profile_name))
                || (comps.len() == 2
                    && comps[0].to_str() == Some(tool.provider_key())
                    && comps[1].to_str().is_some_and(is_safe_single_profile_name))
        };

        match tool {
            ShimTool::Claude | ShimTool::Codex => {
                ensure!(
                    env_norm == cfg_norm,
                    "For {}, env_home and config_root must be identical.",
                    tool.display_name()
                );
                let native_dir = home_canon.join(tool.native_rel());
                let prefix = format!(".{}-", tool.provider_key());
                let allowed = env_norm == native_dir
                    || (env_norm.parent() == Some(home_canon.as_path())
                        && env_norm
                            .file_name()
                            .and_then(OsStr::to_str)
                            .is_some_and(|n| {
                                is_safe_single_profile_name(n)
                                    && n.starts_with(&prefix)
                                    && n.len() > prefix.len()
                            }))
                    || is_allowed_store_profile(&env_norm);
                ensure!(
                    allowed,
                    "Destination profile path is outside allowed {} directories.",
                    tool.display_name()
                );
                if env_missing {
                    profiles::private_dir(&env_norm)?;
                }
            }
            ShimTool::Antigravity | ShimTool::Grok | ShimTool::Gemini => {
                let crew_homes = home_canon.join(".crew-homes");
                let allowed_home = env_norm == home_canon
                    || (env_norm.parent() == Some(crew_homes.as_path())
                        && env_norm
                            .file_name()
                            .and_then(OsStr::to_str)
                            .is_some_and(is_safe_single_profile_name))
                    || is_allowed_store_profile(&env_norm);
                ensure!(
                    allowed_home,
                    "Destination home path is outside allowed {} profile roots.",
                    tool.display_name()
                );
                ensure!(
                    cfg_norm == env_norm.join(tool.native_rel()),
                    "Destination config_root does not match {} layout under env_home.",
                    tool.display_name()
                );
                if env_missing {
                    profiles::private_dir(&env_norm)?;
                }
                if cfg_missing {
                    profiles::private_dir(&cfg_norm)?;
                }
            }
        }
    }

    validate_tool_default(data_dir, home, tool, entry)
}

/// Lock-free atomic read of `active-defaults.json`. Returns `Ok(None)` if the file does not exist.
pub fn read_defaults(data_dir: &Path) -> Result<Option<ActiveDefaults>> {
    let path = defaults_path(data_dir);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(meta) => {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "active-defaults.json must be a regular file."
            );
        }
    }
    profiles::reject_symlink_ancestors(&path, "active-defaults.json")?;
    let bytes = profiles::read_bounded(&path, MAX_DEFAULTS_BYTES)?;
    let parsed: ActiveDefaults =
        serde_json::from_slice(&bytes).context("active-defaults.json is malformed.")?;
    ensure!(
        parsed.version == SCHEMA_VERSION,
        "Unsupported active-defaults.json schema version."
    );
    for (k, entry) in &parsed.tools {
        let Some(tool) = ShimTool::parse(k) else {
            bail!("Unknown tool key in active-defaults.json.");
        };
        ensure!(
            tool.provider_key() == k,
            "Non-canonical tool key in active-defaults.json."
        );
        validate_account_key(&entry.account_key)?;
        validate_strict_label(&entry.label)?;
    }
    Ok(Some(parsed))
}

fn ensure_private_dir(path: &Path, label: &str) -> Result<()> {
    profiles::reject_symlink_ancestors(path, label)?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        !profiles::is_link(&meta) && meta.is_dir(),
        "{label} must be a real directory."
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn acquire_defaults_lock(data_dir: &Path) -> Result<fs::File> {
    ensure_private_dir(data_dir, "Trogdor data directory")?;
    let lock_path = defaults_lock_path(data_dir);
    if let Ok(meta) = fs::symlink_metadata(&lock_path) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "active-defaults.lock must not be a symbolic link."
        );
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(&lock_path)?;
    ensure!(
        file.metadata()?.is_file(),
        "active-defaults.lock must be a regular file."
    );
    file.lock_exclusive()?;
    Ok(file)
}

fn write_defaults_atomic(data_dir: &Path, defaults: &ActiveDefaults) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(defaults)?;
    ensure!(
        bytes.len() <= MAX_DEFAULTS_BYTES,
        "active-defaults.json exceeds size limit."
    );
    let tmp = data_dir.join(format!(
        ".active-defaults.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    profiles::write_private_new(&tmp, &bytes)?;
    let dst = defaults_path(data_dir);
    if let Err(e) = fs::rename(&tmp, &dst) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Outcome of updating `active-defaults.json` while reconciling stale auto-switched Maestro routes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultChangeOutcome {
    pub defaults: ActiveDefaults,
    /// Number of auto-switched Maestro agent routes cleared so those agents follow the new default.
    pub maestro_auto_routes_cleared: usize,
    /// Number of Maestro agent routes for this tool that remain explicitly pinned (`manual_pin` or `auto_switch: false`).
    pub maestro_pinned_routes_remaining: usize,
}

/// Atomically persist a system-wide default for `tool` and reconcile any stale auto-switched
/// Maestro per-agent routes for `tool` so Maestro agents follow the newly selected default
/// (while preserving explicit manual pins and `auto_switch: false` opt-out pins).
/// If `expected_tool_set_at_ms` is `Some(expected)`, aborts cleanly if `tool`'s current entry
/// `set_at_ms` differs from `expected` (per-tool CAS so unrelated tool flips never self-cancel).
pub fn set_default_reconciling_maestro_routes(
    data_dir: &Path,
    home: &Path,
    tool: ShimTool,
    mut entry: ToolDefault,
    expected_tool_set_at_ms: Option<Option<i64>>,
    now_ms: i64,
) -> Result<DefaultChangeOutcome> {
    entry.label = clean_label(&entry.label, 80)?;
    let (env_canon, cfg_canon) = validate_tool_default(data_dir, home, tool, &entry)?;
    entry.env_home = env_canon;
    entry.config_root = cfg_canon;
    entry.set_at_ms = now_ms;

    let current = {
        let _lock = acquire_defaults_lock(data_dir)?;
        let mut current = read_defaults(data_dir)?.unwrap_or_else(|| ActiveDefaults::empty(0));
        if let Some(expected) = expected_tool_set_at_ms {
            let actual = current.get(tool).map(|d| d.set_at_ms);
            ensure!(
                actual == expected,
                "System default for {} changed externally; queued switch was cancelled.",
                tool.binary_name()
            );
        }
        let prev_tool_ts = current.get(tool).map_or(0, |d| d.set_at_ms);
        entry.set_at_ms = now_ms.max(prev_tool_ts.saturating_add(1));
        current.version = SCHEMA_VERSION;
        current.updated_at_ms = now_ms.max(current.updated_at_ms.saturating_add(1));
        current.tools.insert(tool.provider_key().to_string(), entry);
        write_defaults_atomic(data_dir, &current)?;
        current
    };

    // Reconcile stale auto-switched Maestro routes AFTER releasing `active-defaults.lock`
    // so lock acquisition order never nests. Fails closed on symlink/corrupt route files
    // without undoing the committed system default.
    let (cleared, remaining) =
        clear_auto_maestro_routes_for_tool(data_dir, Some(tool), now_ms).unwrap_or((0, 0));
    Ok(DefaultChangeOutcome {
        defaults: current,
        maestro_auto_routes_cleared: cleared,
        maestro_pinned_routes_remaining: remaining,
    })
}

/// Atomically persist a system-wide default for `tool`.
/// If `expected_tool_set_at_ms` is `Some(expected)`, aborts cleanly if `tool`'s current entry
/// `set_at_ms` differs from `expected` (per-tool CAS so unrelated tool flips never self-cancel).
pub fn set_default(
    data_dir: &Path,
    home: &Path,
    tool: ShimTool,
    entry: ToolDefault,
    expected_tool_set_at_ms: Option<Option<i64>>,
    now_ms: i64,
) -> Result<ActiveDefaults> {
    set_default_reconciling_maestro_routes(
        data_dir,
        home,
        tool,
        entry,
        expected_tool_set_at_ms,
        now_ms,
    )
    .map(|outcome| outcome.defaults)
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaestroAgentRoute {
    pub agent_id: String,
    pub tool: ShimTool,
    pub target: ToolDefault,
    #[serde(default = "default_true")]
    pub auto_switch: bool,
    /// True when explicitly pinned by the user for this specific agent; false for
    /// Trogdor auto-switch routes (and legacy pre-flag entries), which automatically
    /// yield when the user changes the provider's system default.
    #[serde(default)]
    pub manual_pin: bool,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaestroAgentRoutes {
    pub version: u32,
    pub updated_at_ms: i64,
    pub agents: BTreeMap<String, MaestroAgentRoute>,
    #[serde(default)]
    pub auto_switch_opt_out: BTreeSet<String>,
}

impl MaestroAgentRoutes {
    pub fn empty(now_ms: i64) -> Self {
        Self {
            version: MAESTRO_ROUTES_VERSION,
            updated_at_ms: now_ms,
            agents: BTreeMap::new(),
            auto_switch_opt_out: BTreeSet::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaestroTurnRecord {
    pub agent_id: String,
    #[serde(default)]
    pub tab_id: Option<String>,
    #[serde(default)]
    pub query_source: Option<String>,
    pub tool: ShimTool,
    #[serde(default)]
    pub account_key: Option<String>,
    #[serde(default)]
    pub account_label: Option<String>,
    #[serde(default)]
    pub config_root: Option<PathBuf>,
    pub pid: u32,
    pub turn_started_at_ms: i64,
    pub turn_count: u64,
}

/// Strictly validate a Maestro agent identifier before using it in filenames, CLI args, or route maps.
pub fn validate_maestro_agent_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 128
            && id.as_bytes()[0].is_ascii_alphanumeric()
            && !id.contains("..")
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "Invalid Maestro agent ID."
    );
    Ok(())
}

fn sanitize_optional_meta(raw: Option<String>, max_chars: usize) -> Option<String> {
    let raw = raw?;
    let clean: String = raw
        .chars()
        .filter(|c| !is_unsafe_shim_char(*c))
        .take(max_chars)
        .collect();
    let trimmed = clean.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Lock-free atomic read of `maestro-agent-routes.json`. Returns `Ok(None)` if absent.
pub fn read_maestro_agent_routes(data_dir: &Path) -> Result<Option<MaestroAgentRoutes>> {
    let path = maestro_agent_routes_path(data_dir);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(meta) => {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "maestro-agent-routes.json must be a regular file."
            );
        }
    }
    profiles::reject_symlink_ancestors(&path, "maestro-agent-routes.json")?;
    let bytes = profiles::read_bounded(&path, MAX_MAESTRO_ROUTES_BYTES)?;
    let parsed: MaestroAgentRoutes =
        serde_json::from_slice(&bytes).context("maestro-agent-routes.json is malformed.")?;
    ensure!(
        parsed.version == MAESTRO_ROUTES_VERSION,
        "Unsupported maestro-agent-routes.json schema version."
    );
    ensure!(
        parsed.agents.len() <= MAX_MAESTRO_AGENT_ROUTES,
        "maestro-agent-routes.json exceeds maximum route count."
    );
    ensure!(
        parsed.auto_switch_opt_out.len() <= MAX_MAESTRO_AGENT_ROUTES,
        "maestro-agent-routes.json exceeds maximum opt-out count."
    );
    for (key, route) in &parsed.agents {
        validate_maestro_agent_id(key)?;
        ensure!(
            route.agent_id == *key,
            "Mismatched agent_id in maestro-agent-routes.json."
        );
        validate_account_key(&route.target.account_key)?;
        validate_strict_label(&route.target.label)?;
    }
    for agent_id in &parsed.auto_switch_opt_out {
        validate_maestro_agent_id(agent_id)?;
    }
    Ok(Some(parsed))
}

fn acquire_maestro_routes_lock(data_dir: &Path) -> Result<fs::File> {
    ensure_private_dir(data_dir, "Trogdor data directory")?;
    let lock_path = maestro_agent_routes_lock_path(data_dir);
    if let Ok(meta) = fs::symlink_metadata(&lock_path) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "maestro-agent-routes.lock must not be a symbolic link."
        );
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(&lock_path)?;
    ensure!(
        file.metadata()?.is_file(),
        "maestro-agent-routes.lock must be a regular file."
    );
    file.lock_exclusive()?;
    Ok(file)
}

fn write_maestro_routes_atomic(data_dir: &Path, routes: &MaestroAgentRoutes) -> Result<()> {
    let dst = maestro_agent_routes_path(data_dir);
    profiles::reject_symlink_ancestors(&dst, "maestro-agent-routes.json")?;
    if let Ok(meta) = fs::symlink_metadata(&dst) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "maestro-agent-routes.json must be a regular file."
        );
    }
    let bytes = serde_json::to_vec_pretty(routes)?;
    ensure!(
        bytes.len() <= MAX_MAESTRO_ROUTES_BYTES,
        "maestro-agent-routes.json exceeds size limit."
    );
    let tmp = data_dir.join(format!(
        ".maestro-agent-routes.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    profiles::write_private_new(&tmp, &bytes)?;
    if let Err(e) = fs::rename(&tmp, &dst) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Atomically persist a per-agent Maestro route override with explicit `manual_pin` provenance
/// and return the updated route table along with the prior route (if any) captured inside the
/// same exclusive file lock.
/// When `auto_switch` is `None`, preserves the prior route's `auto_switch` or
/// `!auto_switch_opt_out.contains(agent_id)`.
#[allow(clippy::too_many_arguments)]
pub fn set_maestro_agent_route_with_pin_returning_prior(
    data_dir: &Path,
    home: &Path,
    agent_id: &str,
    tool: ShimTool,
    mut entry: ToolDefault,
    auto_switch: Option<bool>,
    manual_pin: bool,
    now_ms: i64,
) -> Result<(MaestroAgentRoutes, Option<MaestroAgentRoute>)> {
    validate_maestro_agent_id(agent_id)?;
    entry.label = clean_label(&entry.label, 80)?;
    let (env_canon, cfg_canon) = validate_tool_default(data_dir, home, tool, &entry)?;
    entry.env_home = env_canon;
    entry.config_root = cfg_canon;

    let _lock = acquire_maestro_routes_lock(data_dir)?;
    let mut current =
        read_maestro_agent_routes(data_dir)?.unwrap_or_else(|| MaestroAgentRoutes::empty(0));
    let prior_route = current.agents.get(agent_id).cloned();
    if prior_route.is_none() {
        ensure!(
            current.agents.len() < MAX_MAESTRO_AGENT_ROUTES,
            "Maximum Maestro agent routes ({MAX_MAESTRO_AGENT_ROUTES}) reached."
        );
    }
    let effective_auto_switch = auto_switch.unwrap_or_else(|| {
        prior_route
            .as_ref()
            .map(|r| r.auto_switch)
            .unwrap_or_else(|| !current.auto_switch_opt_out.contains(agent_id))
    });
    if effective_auto_switch {
        current.auto_switch_opt_out.remove(agent_id);
    } else {
        if !current.auto_switch_opt_out.contains(agent_id) {
            ensure!(
                current.auto_switch_opt_out.len() < MAX_MAESTRO_AGENT_ROUTES,
                "Maximum Maestro auto-switch opt-out entries ({MAX_MAESTRO_AGENT_ROUTES}) reached."
            );
        }
        current.auto_switch_opt_out.insert(agent_id.to_string());
    }
    let prev_ts = prior_route
        .as_ref()
        .map_or(0, |r| r.updated_at_ms.max(r.target.set_at_ms));
    let next_ts = now_ms.max(prev_ts.saturating_add(1));
    entry.set_at_ms = next_ts;
    current.version = MAESTRO_ROUTES_VERSION;
    current.updated_at_ms = now_ms.max(current.updated_at_ms.saturating_add(1));
    current.agents.insert(
        agent_id.to_string(),
        MaestroAgentRoute {
            agent_id: agent_id.to_string(),
            tool,
            target: entry,
            auto_switch: effective_auto_switch,
            manual_pin,
            updated_at_ms: next_ts,
        },
    );
    write_maestro_routes_atomic(data_dir, &current)?;
    Ok((current, prior_route))
}

/// Atomically persist a manually pinned per-agent Maestro route override and return the updated
/// route table along with the prior route (if any) captured inside the same exclusive file lock.
pub fn set_maestro_agent_route_returning_prior(
    data_dir: &Path,
    home: &Path,
    agent_id: &str,
    tool: ShimTool,
    entry: ToolDefault,
    auto_switch: Option<bool>,
    now_ms: i64,
) -> Result<(MaestroAgentRoutes, Option<MaestroAgentRoute>)> {
    set_maestro_agent_route_with_pin_returning_prior(
        data_dir,
        home,
        agent_id,
        tool,
        entry,
        auto_switch,
        true,
        now_ms,
    )
}

/// Atomically persist a manually pinned per-agent Maestro route override.
pub fn set_maestro_agent_route(
    data_dir: &Path,
    home: &Path,
    agent_id: &str,
    tool: ShimTool,
    entry: ToolDefault,
    auto_switch: bool,
    now_ms: i64,
) -> Result<MaestroAgentRoutes> {
    set_maestro_agent_route_with_pin_returning_prior(
        data_dir,
        home,
        agent_id,
        tool,
        entry,
        Some(auto_switch),
        true,
        now_ms,
    )
    .map(|(routes, _)| routes)
}

/// Atomically remove all non-manual (`!manual_pin && auto_switch`) Maestro routes for `tool`
/// (or all tools if `None`), so Maestro agents follow the updated provider system default while
/// explicit user pins (`manual_pin == true`) and opt-out pins (`auto_switch == false`) stay intact.
/// Returns `(cleared_count, remaining_pinned_count_for_tool)`.
pub fn clear_auto_maestro_routes_for_tool(
    data_dir: &Path,
    tool: Option<ShimTool>,
    now_ms: i64,
) -> Result<(usize, usize)> {
    let dst = maestro_agent_routes_path(data_dir);
    match fs::symlink_metadata(&dst) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(e) => return Err(e.into()),
        Ok(meta) => {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "maestro-agent-routes.json must be a regular file."
            );
        }
    }
    profiles::reject_symlink_ancestors(&dst, "maestro-agent-routes.json")?;
    let _lock = acquire_maestro_routes_lock(data_dir)?;
    let Some(mut current) = read_maestro_agent_routes(data_dir)? else {
        return Ok((0, 0));
    };

    let mut cleared = 0usize;
    let mut remaining = 0usize;
    current.agents.retain(|_, route| {
        let matches_tool = tool.is_none_or(|t| route.tool == t);
        if !matches_tool {
            return true;
        }
        if !route.manual_pin && route.auto_switch {
            cleared += 1;
            false
        } else {
            remaining += 1;
            true
        }
    });

    if cleared > 0 {
        current.version = MAESTRO_ROUTES_VERSION;
        current.updated_at_ms = now_ms.max(current.updated_at_ms.saturating_add(1));
        write_maestro_routes_atomic(data_dir, &current)?;
    }
    Ok((cleared, remaining))
}

/// Toggle `auto_switch` for any valid Maestro agent ID. Persists opt-outs in
/// `auto_switch_opt_out` without pinning unpinned (`ProviderDefault` / `NativeProfile`) agents,
/// and updates `route.auto_switch` if a pinned route exists.
/// Returns `Ok(Some(routes))` for backwards compatibility with callers inspecting `Option`.
pub fn set_maestro_agent_auto_switch(
    data_dir: &Path,
    agent_id: &str,
    auto_switch: bool,
    now_ms: i64,
) -> Result<Option<MaestroAgentRoutes>> {
    validate_maestro_agent_id(agent_id)?;
    let _lock = acquire_maestro_routes_lock(data_dir)?;
    let mut current =
        read_maestro_agent_routes(data_dir)?.unwrap_or_else(|| MaestroAgentRoutes::empty(0));
    if auto_switch {
        current.auto_switch_opt_out.remove(agent_id);
    } else {
        if !current.auto_switch_opt_out.contains(agent_id) {
            ensure!(
                current.auto_switch_opt_out.len() < MAX_MAESTRO_AGENT_ROUTES,
                "Maximum Maestro auto-switch opt-out entries ({MAX_MAESTRO_AGENT_ROUTES}) reached."
            );
        }
        current.auto_switch_opt_out.insert(agent_id.to_string());
    }
    if let Some(route) = current.agents.get_mut(agent_id) {
        route.auto_switch = auto_switch;
        route.updated_at_ms = now_ms.max(route.updated_at_ms.saturating_add(1));
    }
    current.version = MAESTRO_ROUTES_VERSION;
    current.updated_at_ms = now_ms.max(current.updated_at_ms.saturating_add(1));
    write_maestro_routes_atomic(data_dir, &current)?;
    Ok(Some(current))
}

/// Atomically remove a per-agent route override. Fails closed if `maestro-agent-routes.json` is
/// corrupt or unreadable rather than wiping unrelated agents.
pub fn clear_maestro_agent_route(
    data_dir: &Path,
    agent_id: &str,
    now_ms: i64,
) -> Result<MaestroAgentRoutes> {
    validate_maestro_agent_id(agent_id)?;
    let _lock = acquire_maestro_routes_lock(data_dir)?;
    let dst = maestro_agent_routes_path(data_dir);
    profiles::reject_symlink_ancestors(&dst, "maestro-agent-routes.json")?;
    if let Ok(meta) = fs::symlink_metadata(&dst) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "maestro-agent-routes.json must be a regular file."
        );
    }
    let mut current =
        read_maestro_agent_routes(data_dir)?.unwrap_or_else(|| MaestroAgentRoutes::empty(0));
    current.agents.remove(agent_id);
    current.version = MAESTRO_ROUTES_VERSION;
    current.updated_at_ms = now_ms.max(current.updated_at_ms.saturating_add(1));
    write_maestro_routes_atomic(data_dir, &current)?;
    Ok(current)
}

fn read_single_turn_record(path: &Path) -> Option<MaestroTurnRecord> {
    let meta = fs::symlink_metadata(path).ok()?;
    if profiles::is_link(&meta) || !meta.is_file() || meta.len() > MAX_MAESTRO_TURN_BYTES as u64 {
        return None;
    }
    let bytes = profiles::read_bounded(path, MAX_MAESTRO_TURN_BYTES).ok()?;
    let mut rec: MaestroTurnRecord = serde_json::from_slice(&bytes).ok()?;
    validate_maestro_agent_id(&rec.agent_id).ok()?;
    rec.tab_id = sanitize_optional_meta(rec.tab_id, 128);
    rec.query_source = sanitize_optional_meta(rec.query_source, 64);
    rec.account_label = sanitize_optional_meta(rec.account_label, 120);
    rec.account_key = sanitize_optional_meta(rec.account_key, 160);
    Some(rec)
}

/// Direct lookup of `maestro-turns/<agent_id>.json` without directory-scan caps.
pub fn read_maestro_turn_record(data_dir: &Path, agent_id: &str) -> Option<MaestroTurnRecord> {
    validate_maestro_agent_id(agent_id).ok()?;
    let dir = maestro_turns_dir(data_dir);
    profiles::reject_symlink_ancestors(&dir, "Maestro turns directory").ok()?;
    let dir_meta = fs::symlink_metadata(&dir).ok()?;
    if profiles::is_link(&dir_meta) || !dir_meta.is_dir() {
        return None;
    }
    let path = dir.join(format!("{agent_id}.json"));
    profiles::reject_symlink_ancestors(&path, "Maestro turn record").ok()?;
    let rec = read_single_turn_record(&path)?;
    (rec.agent_id == agent_id).then_some(rec)
}

fn acquire_maestro_turns_lock(turns_dir: &Path) -> Result<fs::File> {
    let lock_path = maestro_turns_lock_path(turns_dir);
    profiles::reject_symlink_ancestors(&lock_path, "Maestro turns lock")?;
    if let Ok(meta) = fs::symlink_metadata(&lock_path) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "maestro-turns/.turns.lock must not be a symbolic link."
        );
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(&lock_path)?;
    ensure!(
        file.metadata()?.is_file(),
        "maestro-turns/.turns.lock must be a regular file."
    );
    file.lock_exclusive()?;
    Ok(file)
}

/// Atomically write `maestro-turns/<agent_id>.json` (mode `0600`), preserving & incrementing
/// prior `turn_count`, preventing stale out-of-order turn records from clobbering a newer live
/// turn PID/timestamp, and rejecting symlinks or exceeding 512 turn files.
pub fn record_maestro_turn(data_dir: &Path, record: &MaestroTurnRecord) -> Result<()> {
    validate_maestro_agent_id(&record.agent_id)?;
    ensure_private_dir(data_dir, "Trogdor data directory")?;
    let dir = maestro_turns_dir(data_dir);
    ensure_private_dir(&dir, "Maestro turns directory")?;

    let _lock = acquire_maestro_turns_lock(&dir)?;

    let dst = dir.join(format!("{}.json", record.agent_id));
    profiles::reject_symlink_ancestors(&dst, "Maestro turn record")?;
    let existed = match fs::symlink_metadata(&dst) {
        Ok(meta) => {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "Maestro turn record must be a regular file."
            );
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };

    let prior = if existed {
        read_single_turn_record(&dst)
    } else {
        let mut json_files: Vec<PathBuf> = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let Ok(entry) = entry else {
                continue;
            };
            let name = entry.file_name();
            if name
                .to_str()
                .is_some_and(|n| !n.starts_with('.') && n.ends_with(".json"))
            {
                json_files.push(entry.path());
            }
        }
        if json_files.len() >= MAX_MAESTRO_AGENT_ROUTES {
            // LRU-evict stale (non-live-PID) turn records so new Maestro agents never get
            // permanently blinded once historical turn records accumulate past 512.
            let mut evictable: Vec<(i64, PathBuf)> = Vec::new();
            for path in &json_files {
                let Ok(meta) = fs::symlink_metadata(path) else {
                    continue;
                };
                if profiles::is_link(&meta) || !meta.is_file() {
                    continue;
                }
                match read_single_turn_record(path) {
                    Some(rec) if is_turn_pid_alive(&rec) => {}
                    Some(rec) => evictable.push((rec.turn_started_at_ms, path.clone())),
                    None => evictable.push((i64::MIN, path.clone())),
                }
            }
            evictable.sort_by_key(|(ts, _)| *ts);
            let need_free = json_files
                .len()
                .saturating_sub(MAX_MAESTRO_AGENT_ROUTES)
                .saturating_add(1);
            let mut evicted = 0usize;
            for (_, victim) in evictable.into_iter().take(need_free) {
                if fs::remove_file(&victim).is_ok() {
                    evicted += 1;
                }
            }
            if json_files.len().saturating_sub(evicted) >= MAX_MAESTRO_AGENT_ROUTES {
                bail!(
                    "Maestro turns directory reached limit of {MAX_MAESTRO_AGENT_ROUTES} live files."
                );
            }
        }
        None
    };

    let prior_count = prior.as_ref().map_or(0, |r| r.turn_count);
    let next_count = if prior_count > 0 {
        prior_count.saturating_add(1)
    } else {
        record.turn_count.max(1)
    };

    let next = if let Some(prev) = prior
        && record.turn_started_at_ms < prev.turn_started_at_ms
    {
        // Stale out-of-order turn write: preserve the newer turn's PID, timestamp, and
        // attribution while still recording the cumulative turn increment.
        MaestroTurnRecord {
            turn_count: next_count,
            ..prev
        }
    } else {
        let mut incoming = record.clone();
        incoming.tab_id = sanitize_optional_meta(incoming.tab_id, 128);
        incoming.query_source = sanitize_optional_meta(incoming.query_source, 64);
        incoming.account_label = sanitize_optional_meta(incoming.account_label, 120);
        incoming.account_key = sanitize_optional_meta(incoming.account_key, 160);
        incoming.turn_count = next_count;
        incoming
    };

    let bytes = serde_json::to_vec_pretty(&next)?;
    ensure!(
        bytes.len() <= MAX_MAESTRO_TURN_BYTES,
        "Maestro turn record exceeds size limit."
    );

    let tmp = dir.join(format!(
        ".turn.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    profiles::write_private_new(&tmp, &bytes)?;
    if let Ok(meta) = fs::symlink_metadata(&dst)
        && profiles::is_link(&meta)
    {
        let _ = fs::remove_file(&tmp);
        bail!("Maestro turn record must not be a symbolic link.");
    }
    if let Err(e) = fs::rename(&tmp, &dst) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Read up to 512 regular non-symlink `.json` turn telemetry records from `maestro-turns/`.
pub fn read_maestro_turn_records(data_dir: &Path) -> Vec<MaestroTurnRecord> {
    let dir = maestro_turns_dir(data_dir);
    if profiles::reject_symlink_ancestors(&dir, "Maestro turns directory").is_err() {
        return Vec::new();
    }
    let Ok(meta) = fs::symlink_metadata(&dir) else {
        return Vec::new();
    };
    if profiles::is_link(&meta) || !meta.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for entry in entries.take(MAX_MAESTRO_AGENT_ROUTES * 2) {
        if records.len() >= MAX_MAESTRO_AGENT_ROUTES {
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.starts_with('.') || !name_str.ends_with(".json") {
            continue;
        }
        let Some(stem) = name_str.strip_suffix(".json") else {
            continue;
        };
        if validate_maestro_agent_id(stem).is_err() {
            continue;
        }
        let path = entry.path();
        if let Some(rec) = read_single_turn_record(&path)
            && rec.agent_id == stem
        {
            records.push(rec);
        }
    }
    records
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaestroSessionAlias {
    pub tool: ShimTool,
    pub virtual_session_id: String,
    pub real_session_id: String,
    pub account_key: String,
    pub config_root: PathBuf,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaestroSessionAliases {
    pub version: u32,
    pub updated_at_ms: i64,
    /// Keyed by `"{tool.provider_key()}:{virtual_session_id}"`.
    pub aliases: BTreeMap<String, MaestroSessionAlias>,
}

impl MaestroSessionAliases {
    pub fn empty(now_ms: i64) -> Self {
        Self {
            version: MAESTRO_SESSION_ALIASES_VERSION,
            updated_at_ms: now_ms,
            aliases: BTreeMap::new(),
        }
    }
}

pub fn maestro_session_alias_key(tool: ShimTool, virtual_session_id: &str) -> String {
    format!("{}:{virtual_session_id}", tool.provider_key())
}

/// Lock-free atomic read of `maestro-session-aliases.json`. Returns `Ok(None)` if absent.
/// Rejects symlinks, oversized files, unknown fields, and unsafe session IDs.
pub fn read_maestro_session_aliases(data_dir: &Path) -> Result<Option<MaestroSessionAliases>> {
    let path = maestro_session_aliases_path(data_dir);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(meta) => {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "maestro-session-aliases.json must be a regular file."
            );
        }
    }
    profiles::reject_symlink_ancestors(&path, "maestro-session-aliases.json")?;
    let bytes = profiles::read_bounded(&path, MAX_MAESTRO_SESSION_ALIASES_BYTES)?;
    let parsed: MaestroSessionAliases =
        serde_json::from_slice(&bytes).context("maestro-session-aliases.json is malformed.")?;
    ensure!(
        parsed.version == MAESTRO_SESSION_ALIASES_VERSION,
        "Unsupported maestro-session-aliases.json schema version."
    );
    ensure!(
        parsed.aliases.len() <= MAX_MAESTRO_SESSION_ALIASES,
        "maestro-session-aliases.json exceeds maximum alias count."
    );
    for (key, entry) in &parsed.aliases {
        ensure!(
            is_safe_session_id(&entry.virtual_session_id),
            "Invalid virtual_session_id in maestro-session-aliases.json."
        );
        ensure!(
            is_safe_session_id(&entry.real_session_id),
            "Invalid real_session_id in maestro-session-aliases.json."
        );
        ensure!(
            maestro_session_alias_key(entry.tool, &entry.virtual_session_id) == *key,
            "Mismatched alias key in maestro-session-aliases.json."
        );
        validate_account_key(&entry.account_key)?;
        ensure!(
            entry.config_root.is_absolute() && !has_parent_dir_component(&entry.config_root),
            "Invalid config_root in maestro-session-aliases.json."
        );
    }
    Ok(Some(parsed))
}

fn acquire_maestro_session_aliases_lock(data_dir: &Path) -> Result<fs::File> {
    ensure_private_dir(data_dir, "Trogdor data directory")?;
    let lock_path = maestro_session_aliases_lock_path(data_dir);
    if let Ok(meta) = fs::symlink_metadata(&lock_path) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "maestro-session-aliases.lock must not be a symbolic link."
        );
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(&lock_path)?;
    ensure!(
        file.metadata()?.is_file(),
        "maestro-session-aliases.lock must be a regular file."
    );
    file.lock_exclusive()?;
    Ok(file)
}

fn write_maestro_session_aliases_atomic(
    data_dir: &Path,
    store: &MaestroSessionAliases,
) -> Result<()> {
    let dst = maestro_session_aliases_path(data_dir);
    profiles::reject_symlink_ancestors(&dst, "maestro-session-aliases.json")?;
    if let Ok(meta) = fs::symlink_metadata(&dst) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "maestro-session-aliases.json must be a regular file."
        );
    }
    let bytes = serde_json::to_vec_pretty(store)?;
    ensure!(
        bytes.len() <= MAX_MAESTRO_SESSION_ALIASES_BYTES,
        "maestro-session-aliases.json exceeds size limit."
    );
    let tmp = data_dir.join(format!(
        ".maestro-session-aliases.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    profiles::write_private_new(&tmp, &bytes)?;
    if let Err(e) = fs::rename(&tmp, &dst) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Atomically persist or update a session alias in `maestro-session-aliases.json` (mode `0600`),
/// applying LRU eviction by `updated_at_ms` when exceeding `MAX_MAESTRO_SESSION_ALIASES` (512)
/// or `MAX_MAESTRO_SESSION_ALIASES_BYTES` (256 KiB).
pub fn upsert_maestro_session_alias(
    data_dir: &Path,
    mut alias: MaestroSessionAlias,
) -> Result<MaestroSessionAliases> {
    ensure!(
        is_safe_session_id(&alias.virtual_session_id),
        "Invalid virtual_session_id."
    );
    ensure!(
        is_safe_session_id(&alias.real_session_id),
        "Invalid real_session_id."
    );
    validate_account_key(&alias.account_key)?;
    ensure!(
        alias.config_root.is_absolute() && !has_parent_dir_component(&alias.config_root),
        "Alias config_root must be an absolute path without parent traversal."
    );
    profiles::reject_symlink_ancestors(&alias.config_root, "Alias config_root")?;

    let _lock = acquire_maestro_session_aliases_lock(data_dir)?;
    let mut current =
        read_maestro_session_aliases(data_dir)?.unwrap_or_else(|| MaestroSessionAliases::empty(0));

    let key = maestro_session_alias_key(alias.tool, &alias.virtual_session_id);
    let now_ts = alias
        .updated_at_ms
        .max(current.updated_at_ms.saturating_add(1));
    if alias.updated_at_ms <= 0 {
        alias.updated_at_ms = now_ts;
    }
    current.version = MAESTRO_SESSION_ALIASES_VERSION;
    current.updated_at_ms = now_ts;
    current.aliases.insert(key.clone(), alias);

    while current.aliases.len() > MAX_MAESTRO_SESSION_ALIASES {
        let Some(oldest_key) = current
            .aliases
            .iter()
            .filter(|(k, _)| *k != &key)
            .min_by_key(|(k, v)| (v.updated_at_ms, k.as_str()))
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        current.aliases.remove(&oldest_key);
    }

    while serde_json::to_vec_pretty(&current)?.len() > MAX_MAESTRO_SESSION_ALIASES_BYTES {
        let Some(oldest_key) = current
            .aliases
            .iter()
            .filter(|(k, _)| *k != &key)
            .min_by_key(|(k, v)| (v.updated_at_ms, k.as_str()))
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        current.aliases.remove(&oldest_key);
    }

    write_maestro_session_aliases_atomic(data_dir, &current)?;
    Ok(current)
}

/// Atomically remove an obsolete session alias (e.g., when Maestro upgrades to native rollover).
pub fn remove_maestro_session_alias(
    data_dir: &Path,
    tool: ShimTool,
    virtual_session_id: &str,
    now_ms: i64,
) -> Result<bool> {
    ensure!(
        is_safe_session_id(virtual_session_id),
        "Invalid virtual_session_id."
    );
    let _lock = acquire_maestro_session_aliases_lock(data_dir)?;
    let Some(mut current) = read_maestro_session_aliases(data_dir)? else {
        return Ok(false);
    };
    let key = maestro_session_alias_key(tool, virtual_session_id);
    if current.aliases.remove(&key).is_none() {
        return Ok(false);
    }
    current.version = MAESTRO_SESSION_ALIASES_VERSION;
    current.updated_at_ms = now_ms.max(current.updated_at_ms.saturating_add(1));
    write_maestro_session_aliases_atomic(data_dir, &current)?;
    Ok(true)
}

#[cfg(target_os = "macos")]
fn macos_live_owned_bsdinfo(pid: u32) -> Option<libc::proc_bsdinfo> {
    if pid <= 1 {
        return None;
    }
    let pid_t = libc::pid_t::try_from(pid).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let ret = unsafe {
        libc::proc_pidinfo(
            pid_t,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if ret <= 0 || (ret as usize) < std::mem::size_of::<libc::proc_bsdinfo>() {
        return None;
    }
    let info = unsafe { info.assume_init() };
    const SZOMB: u32 = 5;
    if info.pbi_status == SZOMB || info.pbi_uid != unsafe { libc::geteuid() } {
        return None;
    }
    Some(info)
}

/// Check whether a process ID owned by the current UID is currently alive and not a zombie.
/// `EPERM` (another UID's process) and zombie processes always return `false`.
pub fn is_pid_alive(pid: u32) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_live_owned_bsdinfo(pid).is_some()
    }
    #[cfg(target_os = "linux")]
    {
        if pid <= 1 {
            return false;
        }
        let Ok(pid_t) = libc::pid_t::try_from(pid) else {
            return false;
        };
        // EPERM means another UID's process, which can never be our exec'd turn.
        if unsafe { libc::kill(pid_t, 0) } != 0 {
            return false;
        }
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        let Some(after_comm) = stat.rsplit_once(')').map(|(_, rest)| rest.trim_start()) else {
            return false;
        };
        let Some(state) = after_comm.chars().next() else {
            return false;
        };
        !matches!(state, 'Z' | 'X' | 'x')
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "linux")))]
    {
        if pid <= 1 {
            return false;
        }
        let Ok(pid_t) = libc::pid_t::try_from(pid) else {
            return false;
        };
        unsafe { libc::kill(pid_t, 0) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// Check whether a recorded Maestro turn PID is still alive, owned by our UID, not a zombie,
/// and (on macOS) was not recycled after `record.turn_started_at_ms`.
pub fn is_turn_pid_alive(record: &MaestroTurnRecord) -> bool {
    #[cfg(target_os = "macos")]
    {
        let Some(info) = macos_live_owned_bsdinfo(record.pid) else {
            return false;
        };
        let start_ms = i64::try_from(info.pbi_start_tvsec)
            .unwrap_or(i64::MAX)
            .saturating_mul(1000)
            .saturating_add(i64::try_from(info.pbi_start_tvusec).unwrap_or(0) / 1000);
        start_ms <= record.turn_started_at_ms.saturating_add(5_000)
    }
    #[cfg(not(target_os = "macos"))]
    {
        is_pid_alive(record.pid)
    }
}

/// Resolve the effective profile for a Maestro turn and record hot-path turn telemetry
/// right before `exec()`. Strictly fail-open with zero stdout/stderr output.
pub fn record_maestro_turn_for_env<F>(tool: ShimTool, data_dir: &Path, home: &Path, get_env: F)
where
    F: Fn(&str) -> Option<OsString>,
{
    let Some(agent_id) = get_env("MAESTRO_CALLER_AGENT_ID")
        .and_then(|v| v.into_string().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| validate_maestro_agent_id(s).is_ok())
    else {
        return;
    };

    let tab_id = get_env("MAESTRO_CALLER_TAB_ID").and_then(|v| v.into_string().ok());
    let query_source = get_env("MAESTRO_QUERY_SOURCE").and_then(|v| v.into_string().ok());

    let bypassed = is_truthy_env(get_env("TROGDOR_BYPASS_SHIM").as_deref())
        || is_truthy_env(get_env("TROGDOR_SHIM_BYPASS").as_deref());
    let real_home_canon = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    let explicit_override = caller_explicit_override(tool, &real_home_canon, &get_env);

    let (account_key, account_label, config_root) = if bypassed || explicit_override {
        (None, None, None)
    } else if let Some((target, _env_canon, cfg_canon)) =
        resolve_valid_maestro_route(data_dir, home, &agent_id, tool)
    {
        (
            Some(target.account_key),
            Some(target.label),
            Some(cfg_canon),
        )
    } else if let Ok(Some(defaults)) = read_defaults(data_dir)
        && let Some(def) = defaults.get(tool)
        && let Ok((_env_canon, cfg_canon)) = validate_tool_default(data_dir, home, tool, def)
    {
        (
            Some(def.account_key.clone()),
            Some(def.label.clone()),
            Some(cfg_canon),
        )
    } else {
        (
            Some(format!("native:{}", tool.provider_key())),
            Some("Native profile".to_string()),
            Some(real_home_canon.join(tool.native_rel())),
        )
    };

    let record = MaestroTurnRecord {
        agent_id,
        tab_id,
        query_source,
        tool,
        account_key,
        account_label,
        config_root,
        pid: std::process::id(),
        turn_started_at_ms: crate::now_ms(),
        turn_count: 1,
    };
    let _ = record_maestro_turn(data_dir, &record);
}

/// Extract the parent Maestro agent ID from synthetic sub-agent IDs emitted by Maestro
/// Auto Run (`<agent_id>-batch-<digits>`) and history synopsis (`<agent_id>-synopsis-<digits>`).
pub fn maestro_parent_agent_id(agent_id: &str) -> Option<&str> {
    for marker in ["-batch-", "-synopsis-"] {
        if let Some((prefix, suffix)) = agent_id.rsplit_once(marker)
            && !suffix.is_empty()
            && suffix.len() <= 20
            && suffix.bytes().all(|b| b.is_ascii_digit())
            && validate_maestro_agent_id(prefix).is_ok()
        {
            return Some(prefix);
        }
    }
    None
}

fn resolve_valid_maestro_route(
    data_dir: &Path,
    home: &Path,
    agent_id: &str,
    tool: ShimTool,
) -> Option<(ToolDefault, PathBuf, PathBuf)> {
    let routes = read_maestro_agent_routes(data_dir).ok()??;
    let route = routes
        .agents
        .get(agent_id)
        .filter(|r| r.tool == tool)
        .or_else(|| {
            maestro_parent_agent_id(agent_id)
                .and_then(|parent| routes.agents.get(parent))
                .filter(|r| r.tool == tool)
        })?;
    let (env_canon, cfg_canon) = validate_tool_default(data_dir, home, tool, &route.target).ok()?;
    Some((route.target.clone(), env_canon, cfg_canon))
}

/// Atomically clear one tool's system default (`Some(tool)`) or all defaults (`None`), and
/// clear any stale auto-switched Maestro per-agent routes for the same scope.
/// Recovers cleanly if `active-defaults.json` is a regular non-symlink corrupt file.
pub fn clear_default_reconciling_maestro_routes(
    data_dir: &Path,
    tool: Option<ShimTool>,
    now_ms: i64,
) -> Result<DefaultChangeOutcome> {
    let current = {
        let _lock = acquire_defaults_lock(data_dir)?;
        let dst = defaults_path(data_dir);
        profiles::reject_symlink_ancestors(&dst, "active-defaults.json")?;
        if let Ok(meta) = fs::symlink_metadata(&dst) {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "active-defaults.json must be a regular file."
            );
        }
        let mut current = match read_defaults(data_dir) {
            Ok(Some(d)) => d,
            Ok(None) | Err(_) => ActiveDefaults::empty(0),
        };
        match tool {
            Some(t) => {
                current.tools.remove(t.provider_key());
            }
            None => current.tools.clear(),
        }
        current.version = SCHEMA_VERSION;
        current.updated_at_ms = now_ms.max(current.updated_at_ms.saturating_add(1));
        write_defaults_atomic(data_dir, &current)?;
        current
    };
    let (cleared, remaining) =
        clear_auto_maestro_routes_for_tool(data_dir, tool, now_ms).unwrap_or((0, 0));
    Ok(DefaultChangeOutcome {
        defaults: current,
        maestro_auto_routes_cleared: cleared,
        maestro_pinned_routes_remaining: remaining,
    })
}

/// Atomically clear one tool's system default (`Some(tool)`) or all defaults (`None`).
/// Recovers cleanly if `active-defaults.json` is a regular non-symlink corrupt file.
pub fn clear_default(
    data_dir: &Path,
    tool: Option<ShimTool>,
    now_ms: i64,
) -> Result<ActiveDefaults> {
    clear_default_reconciling_maestro_routes(data_dir, tool, now_ms).map(|o| o.defaults)
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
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
}

fn file_has_shim_magic(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 || meta.len() > 4096 {
        return false;
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let Ok(file) = opts.open(path) else {
        return false;
    };
    let mut buf = Vec::new();
    if file.take(256).read_to_end(&mut buf).is_err() {
        return false;
    }
    let Ok(head) = std::str::from_utf8(&buf) else {
        return false;
    };
    head.starts_with("#!") && head.contains(SHIM_MAGIC_HEADER)
}

/// 3-layer static shim detector shared with `profiles::executable_named` (`INV-SHIM-03`):
/// 1) Path lexically or canonically resides inside `~/.trogdor/shims`
/// 2) Canonical target equals the running `trogdor` executable
/// 3) Small `#!` wrapper containing `# trogdor-shim-v1:`
pub fn is_shim_candidate(
    candidate: &Path,
    shims_dir_lex: Option<&Path>,
    shims_dir_canon: Option<&Path>,
    self_exe_canon: Option<&Path>,
) -> bool {
    if let Some(dir) = shims_dir_lex
        && candidate.starts_with(dir)
    {
        return true;
    }
    if let Ok(canon) = candidate.canonicalize() {
        if let Some(dir) = shims_dir_canon
            && canon.starts_with(dir)
        {
            return true;
        }
        if let Some(self_exe) = self_exe_canon
            && canon == self_exe
        {
            return true;
        }
    }
    file_has_shim_magic(candidate)
}

fn candidate_binary_names(binary: &str) -> Vec<String> {
    if cfg!(windows) {
        vec![format!("{binary}.exe")]
    } else {
        vec![binary.to_string()]
    }
}

fn standard_fallback_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![
        home.join(".gemini/antigravity-cli/bin"),
        home.join(".local/bin"),
        home.join(".cargo/bin"),
        home.join(".grok/bin"),
    ];
    #[cfg(unix)]
    dirs.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    #[cfg(target_os = "linux")]
    dirs.push(PathBuf::from("/snap/bin"));
    #[cfg(target_os = "windows")]
    dirs.push(home.join("AppData/Local/Microsoft/WinGet/Links"));
    dirs
}

/// Resolve the real underlying native CLI binary for `tool`, strictly excluding every Trogdor shim.
pub fn resolve_real_binary(
    tool: ShimTool,
    home: &Path,
    path_env: Option<&OsStr>,
) -> Result<PathBuf> {
    let shims_lex = shims_dir(home);
    let shims_canon = shims_lex.canonicalize().ok();
    let self_exe_canon = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    let names = candidate_binary_names(tool.binary_name());

    let mut dirs: Vec<PathBuf> = path_env
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    dirs.extend(standard_fallback_dirs(home));

    for dir in dirs {
        if !dir.is_absolute() {
            continue;
        }
        if dir == shims_lex || (shims_canon.is_some() && dir.canonicalize().ok() == shims_canon) {
            continue;
        }
        for name in &names {
            let candidate = dir.join(name);
            if !is_executable_file(&candidate) {
                continue;
            }
            if is_shim_candidate(
                &candidate,
                Some(&shims_lex),
                shims_canon.as_deref(),
                self_exe_canon.as_deref(),
            ) {
                continue;
            }
            return Ok(candidate);
        }
    }
    bail!(
        "{} is not installed or not on PATH (excluding Trogdor shims).",
        tool.binary_name()
    )
}

fn first_on_path(binary: &str, path_env: Option<&OsStr>) -> Option<PathBuf> {
    let names = candidate_binary_names(binary);
    let path_env = path_env?;
    for dir in std::env::split_paths(path_env) {
        if !dir.is_absolute() {
            continue;
        }
        for name in &names {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_truthy_env(v: Option<&OsStr>) -> bool {
    v.and_then(OsStr::to_str).is_some_and(|s| {
        let low = s.trim().to_ascii_lowercase();
        matches!(low.as_str(), "1" | "true" | "yes")
    })
}

fn has_nonempty_env(v: Option<&OsStr>) -> bool {
    v.is_some_and(|s| !s.is_empty())
}

fn path_differs_from_home(raw: Option<&OsStr>, real_home_canon: &Path) -> bool {
    let Some(raw) = raw.filter(|s| !s.is_empty()) else {
        return false;
    };
    let p = Path::new(raw);
    match p.canonicalize() {
        Ok(canon) => canon != real_home_canon,
        Err(_) => p != real_home_canon,
    }
}

pub const TROGDOR_MANAGED_HOME_ENV: &str = "TROGDOR_MANAGED_HOME";
pub const TROGDOR_MANAGED_TOOL_ENV: &str = "TROGDOR_MANAGED_TOOL";

fn paths_match_canonical_or_lexical(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn is_trogdor_managed_home<F>(get_env: &F) -> bool
where
    F: Fn(&str) -> Option<OsString>,
{
    let Some(cur_home) = get_env("HOME").filter(|v| !v.is_empty()) else {
        return false;
    };
    let Some(managed_home) = get_env(TROGDOR_MANAGED_HOME_ENV).filter(|v| !v.is_empty()) else {
        return false;
    };
    paths_match_canonical_or_lexical(Path::new(&cur_home), Path::new(&managed_home))
}

fn is_trogdor_managed_home_for_other_tool<F>(tool: ShimTool, get_env: &F) -> bool
where
    F: Fn(&str) -> Option<OsString>,
{
    if !is_trogdor_managed_home(get_env) {
        return false;
    }
    let managed_tool = get_env(TROGDOR_MANAGED_TOOL_ENV).and_then(|v| v.into_string().ok());
    let pinned_tool = get_env("TROGDOR_SHIM_PINNED_TOOL").and_then(|v| v.into_string().ok());
    managed_tool.as_deref() != Some(tool.provider_key())
        && pinned_tool.as_deref() != Some(tool.provider_key())
}

fn reset_cross_tool_managed_home<F>(
    cmd: &mut Command,
    tool: ShimTool,
    real_home_canon: &Path,
    get_env: &F,
) where
    F: Fn(&str) -> Option<OsString>,
{
    if !is_trogdor_managed_home_for_other_tool(tool, get_env) {
        return;
    }
    cmd.env("HOME", real_home_canon)
        .env("USERPROFILE", real_home_canon)
        .env_remove(TROGDOR_MANAGED_HOME_ENV)
        .env_remove(TROGDOR_MANAGED_TOOL_ENV)
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_ACCOUNT");
    if tool != ShimTool::Antigravity
        && get_env(TROGDOR_MANAGED_TOOL_ENV)
            .and_then(|v| v.into_string().ok())
            .as_deref()
            == Some(ShimTool::Antigravity.provider_key())
    {
        cmd.env_remove("AGY_CONFIG_DIR")
            .env_remove("ANTIGRAVITY_APP_DATA_DIR")
            .env_remove("AGY_CLI_FORCE_FILE_TOKEN_STORAGE");
    }
}

fn caller_explicit_override<F>(tool: ShimTool, real_home_canon: &Path, get_env: &F) -> bool
where
    F: Fn(&str) -> Option<OsString>,
{
    if get_env("TROGDOR_SHIM_PINNED_TOOL")
        .and_then(|v| v.into_string().ok())
        .is_some_and(|pinned| pinned == tool.provider_key())
    {
        return true;
    }
    if is_trogdor_managed_home(get_env)
        && get_env(TROGDOR_MANAGED_TOOL_ENV)
            .and_then(|v| v.into_string().ok())
            .as_deref()
            == Some(tool.provider_key())
    {
        return true;
    }
    let user_overrode_home = !is_trogdor_managed_home_for_other_tool(tool, get_env)
        && path_differs_from_home(get_env("HOME").as_deref(), real_home_canon);
    match tool {
        ShimTool::Claude => has_nonempty_env(get_env("CLAUDE_CONFIG_DIR").as_deref()),
        ShimTool::Codex => has_nonempty_env(get_env("CODEX_HOME").as_deref()),
        ShimTool::Antigravity => {
            has_nonempty_env(get_env("AGY_CONFIG_DIR").as_deref()) || user_overrode_home
        }
        ShimTool::Grok => has_nonempty_env(get_env("GROK_HOME").as_deref()) || user_overrode_home,
        ShimTool::Gemini => {
            has_nonempty_env(get_env("GEMINI_CLI_HOME").as_deref())
                || has_nonempty_env(get_env("GEMINI_CONFIG_DIR").as_deref())
                || user_overrode_home
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NativeRolloverHandshake {
    previous_session_id: String,
    to_account: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AliasedStreamProxyPlan {
    tool: ShimTool,
    virtual_session_id: String,
    known_real_session_id: Option<String>,
    dest_account_key: String,
    dest_cfg_canon: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ShimExecMode {
    DirectExec,
    NativeRollover(NativeRolloverHandshake),
    AliasedProxy(AliasedStreamProxyPlan),
}

struct ResolvedTurnAttribution {
    agent_id: Option<String>,
    tab_id: Option<String>,
    query_source: Option<String>,
    account_key: Option<String>,
    account_label: Option<String>,
    config_root: Option<PathBuf>,
    blocked_error: Option<String>,
    /// True when this invocation is a nested child inside an already-attributed turn
    /// (`depth > 0` or `TROGDOR_SHIM_PINNED_TOOL` matches `tool`), so it must not
    /// clobber the parent turn's live PID and account attribution in `maestro-turns/`.
    suppress_turn_record: bool,
    exec_mode: ShimExecMode,
}

fn is_safe_session_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 160
        && !raw.starts_with('.')
        && !raw.starts_with('-')
        && !raw.contains("..")
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Extract an explicit conversation/session resume ID from CLI arguments without executing anything.
pub(crate) fn extract_resumed_session_id(tool: ShimTool, args: &[OsString]) -> Option<String> {
    let take_next = |i: usize| -> Option<String> {
        let next = args.get(i + 1)?.to_str()?.trim();
        is_safe_session_id(next).then(|| next.to_string())
    };
    let split_eq = |s: &str, prefix: &str| -> Option<String> {
        let val = s.strip_prefix(prefix)?.trim();
        is_safe_session_id(val).then(|| val.to_string())
    };

    match tool {
        ShimTool::Antigravity => {
            for (i, arg) in args.iter().enumerate() {
                let Some(s) = arg.to_str() else {
                    continue;
                };
                if s == "--" {
                    break;
                }
                if matches!(s, "--conversation" | "--resume" | "-r") {
                    return take_next(i);
                }
                if let Some(id) = split_eq(s, "--conversation=")
                    .or_else(|| split_eq(s, "--resume="))
                    .or_else(|| split_eq(s, "-r="))
                {
                    return Some(id);
                }
            }
            None
        }
        ShimTool::Claude | ShimTool::Gemini => {
            for (i, arg) in args.iter().enumerate() {
                let Some(s) = arg.to_str() else {
                    continue;
                };
                if s == "--" {
                    break;
                }
                if matches!(s, "--resume" | "-r") {
                    return take_next(i);
                }
                if let Some(id) = split_eq(s, "--resume=").or_else(|| split_eq(s, "-r=")) {
                    return Some(id);
                }
            }
            None
        }
        ShimTool::Grok => {
            for (i, arg) in args.iter().enumerate() {
                let Some(s) = arg.to_str() else {
                    continue;
                };
                if s == "--" {
                    break;
                }
                if s == "--resume" {
                    return take_next(i);
                }
                if let Some(id) = split_eq(s, "--resume=") {
                    return Some(id);
                }
            }
            None
        }
        ShimTool::Codex => find_codex_resume_tokens(args, false)
            .and_then(|(_, s_idx)| args.get(s_idx)?.to_str().map(str::to_string)),
    }
}

fn non_symlink_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !profiles::is_link(&m))
}

fn civil_from_unix_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

/// Extract UTC Unix day number from a standard RFC 9562 UUIDv7 session ID (`8-4-4-4-12`).
fn uuid_v7_utc_days(session_id: &str) -> Option<i64> {
    let b = session_id.as_bytes();
    if b.len() != 36 || b[8] != b'-' || b[13] != b'-' || b[18] != b'-' || b[23] != b'-' {
        return None;
    }
    if b[14] != b'7' {
        return None;
    }
    if !matches!(b[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B') {
        return None;
    }
    let mut hex_ts = String::with_capacity(12);
    for &byte in b[0..8].iter().chain(&b[9..13]) {
        if !byte.is_ascii_hexdigit() {
            return None;
        }
        hex_ts.push(byte as char);
    }
    let ms = u64::from_str_radix(&hex_ts, 16).ok()?;
    // Sanity bounds: 2020-01-01 ..= 2100-01-01
    if !(1_577_836_800_000..=4_102_444_800_000).contains(&ms) {
        return None;
    }
    i64::try_from(ms / 86_400_000).ok()
}

fn match_codex_session_entry(
    path: &Path,
    name_str: &str,
    session_id: &str,
    require_jsonl: bool,
) -> Option<bool> {
    let meta = fs::symlink_metadata(path).ok()?;
    if profiles::is_link(&meta) {
        return None;
    }
    if name_str.contains(session_id)
        && (!require_jsonl || (meta.is_file() && name_str.ends_with(".jsonl")))
    {
        return Some(true);
    }
    Some(false)
}

/// Locate a Codex session file under `<config_root>/sessions` without hitting premature
/// arbitrary-order truncation on large session archives (10k+ rollouts):
/// 1. O(1) UUIDv7 date-directory probe (`sessions/YYYY/MM/DD` for UTC day and ±1 day for local TZ).
/// 2. Reverse-chronological (newest `YYYY/MM/DD` first) bounded DFS fallback (up to 32,768 entries).
fn find_codex_session_file(
    config_root: &Path,
    session_id: &str,
    require_jsonl: bool,
) -> Option<PathBuf> {
    const MAX_CODEX_DAY_DIR_ENTRIES: usize = 4_096;
    const MAX_CODEX_FALLBACK_ENTRIES: usize = 32_768;

    let sessions = config_root.join("sessions");
    if !fs::symlink_metadata(&sessions).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir()) {
        return None;
    }

    // 1. Fast path: UUIDv7 creation-date lookup (`YYYY/MM/DD` ± 1 day for local timezone offset).
    if let Some(utc_days) = uuid_v7_utc_days(session_id) {
        for delta in [0i64, -1, 1] {
            let (year, month, day) = civil_from_unix_days(utc_days.saturating_add(delta));
            let y_dir = sessions.join(format!("{year:04}"));
            let m_dir = y_dir.join(format!("{month:02}"));
            let d_dir = m_dir.join(format!("{day:02}"));
            if !fs::symlink_metadata(&y_dir).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
                || !fs::symlink_metadata(&m_dir).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
                || !fs::symlink_metadata(&d_dir).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
            {
                continue;
            }
            let Ok(entries) = fs::read_dir(&d_dir) else {
                continue;
            };
            for entry in entries.flatten().take(MAX_CODEX_DAY_DIR_ENTRIES) {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                let path = entry.path();
                if match_codex_session_entry(&path, &name_str, session_id, require_jsonl)
                    == Some(true)
                {
                    return Some(path);
                }
            }
        }
    }

    // 2. Fallback: newest-first bounded DFS so non-UUIDv7 or custom session layouts are found
    //    deterministically without arbitrary-order truncation.
    let mut stack = vec![(sessions, 0u8)];
    let mut inspected = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut child_dirs: Vec<(String, PathBuf)> = Vec::new();
        for entry in entries.flatten().take(MAX_CODEX_DAY_DIR_ENTRIES) {
            inspected += 1;
            if inspected > MAX_CODEX_FALLBACK_ENTRIES {
                return None;
            }
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if profiles::is_link(&meta) {
                continue;
            }
            if name_str.contains(session_id)
                && (!require_jsonl || (meta.is_file() && name_str.ends_with(".jsonl")))
            {
                return Some(path);
            }
            if depth < 4 && meta.is_dir() {
                child_dirs.push((name_str.into_owned(), path));
            }
        }
        // Push ascending onto LIFO stack so highest (newest `YYYY`, `MM`, `DD`) pops first.
        child_dirs.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, child) in child_dirs {
            stack.push((child, depth + 1));
        }
    }
    None
}

fn session_exists_in_profile(tool: ShimTool, config_root: &Path, session_id: &str) -> bool {
    if !is_safe_session_id(session_id) || !non_symlink_exists(config_root) {
        return false;
    }
    match tool {
        ShimTool::Antigravity => {
            let conv = config_root.join("conversations");
            non_symlink_exists(&conv.join(format!("{session_id}.db")))
                || non_symlink_exists(&conv.join(format!("{session_id}.pb")))
                || non_symlink_exists(&config_root.join("brain").join(session_id))
        }
        ShimTool::Claude => {
            if non_symlink_exists(
                &config_root
                    .join("sessions")
                    .join(format!("{session_id}.json")),
            ) {
                return true;
            }
            let projects = config_root.join("projects");
            if !fs::symlink_metadata(&projects).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
            {
                return false;
            }
            let Ok(entries) = fs::read_dir(&projects) else {
                return false;
            };
            let target_name = format!("{session_id}.jsonl");
            for entry in entries.flatten().take(256) {
                let path = entry.path();
                if !fs::symlink_metadata(&path).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
                {
                    continue;
                }
                if fs::symlink_metadata(path.join(&target_name))
                    .is_ok_and(|m| !profiles::is_link(&m) && m.is_file())
                {
                    return true;
                }
            }
            false
        }
        ShimTool::Codex => find_codex_session_file(config_root, session_id, false).is_some(),
        ShimTool::Grok => {
            let sessions = config_root.join("sessions");
            let Ok(entries) = fs::read_dir(&sessions) else {
                return false;
            };
            for entry in entries.flatten().take(256) {
                let path = entry.path();
                if path.file_name().and_then(OsStr::to_str) == Some(session_id)
                    || non_symlink_exists(&path.join(session_id))
                {
                    return true;
                }
            }
            false
        }
        ShimTool::Gemini => {
            let tmp = config_root.join("tmp");
            let mut stack = vec![(tmp, 0u8)];
            let mut inspected = 0usize;
            while let Some((dir, depth)) = stack.pop() {
                let Ok(entries) = fs::read_dir(&dir) else {
                    continue;
                };
                for entry in entries.flatten().take(256) {
                    inspected += 1;
                    if inspected > 512 {
                        return false;
                    }
                    let path = entry.path();
                    if entry.file_name().to_string_lossy().contains(session_id)
                        && non_symlink_exists(&path)
                    {
                        return true;
                    }
                    if depth < 3
                        && fs::symlink_metadata(&path)
                            .is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
                    {
                        stack.push((path, depth + 1));
                    }
                }
            }
            false
        }
    }
}

fn candidate_other_profile_roots(
    tool: ShimTool,
    data_dir: &Path,
    real_home_canon: &Path,
    dest_cfg_canon: &Path,
) -> Vec<PathBuf> {
    const MAX_PROFILE_SCAN_DIR_ENTRIES: usize = 4_096;
    const MAX_CANDIDATE_PROFILES: usize = 128;

    let mut out = Vec::new();
    let mut push_if_other = |p: PathBuf| {
        if out.len() >= MAX_CANDIDATE_PROFILES {
            return;
        }
        let Ok(canon) = p.canonicalize() else {
            return;
        };
        if canon != dest_cfg_canon && !out.contains(&canon) {
            out.push(canon);
        }
    };

    // 1. Native profile root.
    push_if_other(real_home_canon.join(tool.native_rel()));

    // 2. Sibling home profiles (e.g. ~/.claude-*, ~/.codex-*) and ~/.crew-homes/*.
    //    Filter BEFORE capping and sort deterministically so developer home directories with
    //    hundreds of dotfiles never drop sibling profiles due to unsorted read_dir order.
    let prefix_dot = format!(".{}-", tool.provider_key());
    let prefix_crew = format!("{}-", tool.provider_key());
    if matches!(tool, ShimTool::Claude | ShimTool::Codex)
        && let Ok(entries) = fs::read_dir(real_home_canon)
    {
        let mut matched_home: Vec<(String, PathBuf)> = Vec::new();
        for entry in entries.take(MAX_PROFILE_SCAN_DIR_ENTRIES).flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with(&prefix_dot)
                && name_str.len() > prefix_dot.len()
                && fs::symlink_metadata(entry.path())
                    .is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
            {
                matched_home.push((name_str.into_owned(), entry.path()));
            }
        }
        matched_home.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, path) in matched_home {
            push_if_other(path);
        }
    }

    let crew_homes = real_home_canon.join(".crew-homes");
    if fs::symlink_metadata(&crew_homes).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
        && let Ok(entries) = fs::read_dir(&crew_homes)
    {
        let mut matched_crew: Vec<(bool, String, PathBuf)> = Vec::new();
        for entry in entries.take(MAX_PROFILE_SCAN_DIR_ENTRIES).flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy().into_owned();
            if name_str.is_empty() || name_str.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if !fs::symlink_metadata(&path).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir()) {
                continue;
            }
            let has_prefix = name_str.starts_with(&prefix_crew);
            let cfg_sub = path.join(tool.native_rel());
            let has_cfg_sub =
                fs::symlink_metadata(&cfg_sub).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir());
            if has_prefix || has_cfg_sub {
                matched_crew.push((!has_prefix, name_str.clone(), cfg_sub));
            }
            // For Claude/Codex, a crew home directory may also directly act as the config root.
            if matches!(tool, ShimTool::Claude | ShimTool::Codex) && !has_cfg_sub && has_prefix {
                matched_crew.push((!has_prefix, format!("{name_str}#direct"), path));
            }
        }
        matched_crew.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        for (_, _, cfg_path) in matched_crew {
            push_if_other(cfg_path);
        }
    }

    // 3. Private Trogdor profiles: current flat layout `data_dir/profiles/<name>`
    //    (e.g. `profiles/tokenburner000`) and legacy `data_dir/profiles/<provider>/<name>`.
    let push_private_profile = |path: PathBuf, push: &mut dyn FnMut(PathBuf)| {
        if matches!(tool, ShimTool::Claude | ShimTool::Codex) {
            push(path);
        } else {
            push(path.join(tool.native_rel()));
        }
    };
    let priv_root = data_dir.join("profiles");
    if fs::symlink_metadata(&priv_root).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
        && let Ok(entries) = fs::read_dir(&priv_root)
    {
        let mut top_entries: Vec<(String, PathBuf)> = Vec::new();
        for entry in entries.take(MAX_PROFILE_SCAN_DIR_ENTRIES).flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if fs::symlink_metadata(&path).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir()) {
                top_entries.push((name, path));
            }
        }
        top_entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, path) in top_entries {
            if name == tool.provider_key()
                && let Ok(nested) = fs::read_dir(&path)
            {
                let mut nested_entries: Vec<(String, PathBuf)> = Vec::new();
                for child in nested.take(MAX_PROFILE_SCAN_DIR_ENTRIES).flatten() {
                    let child_name = child.file_name().to_string_lossy().into_owned();
                    if child_name.starts_with('.') {
                        continue;
                    }
                    let child_path = child.path();
                    if fs::symlink_metadata(&child_path)
                        .is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
                    {
                        nested_entries.push((child_name, child_path));
                    }
                }
                nested_entries.sort_by(|a, b| a.0.cmp(&b.0));
                for (_, child_path) in nested_entries {
                    push_private_profile(child_path, &mut push_if_other);
                }
            }
            push_private_profile(path, &mut push_if_other);
        }
    }

    out
}

const MAX_SHIM_ROLLOVER_HANDOFF_BYTES: usize = 24 * 1024;
const MAX_SHIM_ROLLOVER_COMBINED_PROMPT_BYTES: usize = 192 * 1024;

#[derive(Debug)]
enum CrossAccountResumeOutcome {
    Proceed,
    NativeRollover {
        rewritten_args: Vec<OsString>,
        handshake: NativeRolloverHandshake,
    },
    AliasedProxy {
        rewritten_args: Vec<OsString>,
        proxy: AliasedStreamProxyPlan,
    },
    Blocked(String),
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn find_session_transcript_in_profile(
    tool: ShimTool,
    source_cfg_canon: &Path,
    session_id: &str,
) -> Option<(crate::harvest::Harness, PathBuf)> {
    if !is_safe_session_id(session_id) || !non_symlink_exists(source_cfg_canon) {
        return None;
    }
    match tool {
        ShimTool::Antigravity => {
            let brain = source_cfg_canon.join("brain");
            let conv = brain.join(session_id);
            let sys_gen = conv.join(".system_generated");
            let logs = sys_gen.join("logs");
            let transcript = logs.join("transcript.jsonl");
            if non_symlink_exists(&brain)
                && non_symlink_exists(&conv)
                && non_symlink_exists(&sys_gen)
                && non_symlink_exists(&logs)
                && fs::symlink_metadata(&transcript)
                    .is_ok_and(|m| !profiles::is_link(&m) && m.is_file())
            {
                Some((crate::harvest::Harness::Antigravity, transcript))
            } else {
                None
            }
        }
        ShimTool::Codex => find_codex_session_file(source_cfg_canon, session_id, true)
            .map(|path| (crate::harvest::Harness::Codex, path)),
        ShimTool::Claude => {
            let projects = source_cfg_canon.join("projects");
            if !fs::symlink_metadata(&projects).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
            {
                return None;
            }
            let Ok(entries) = fs::read_dir(&projects) else {
                return None;
            };
            let target_name = format!("{session_id}.jsonl");
            for entry in entries.flatten().take(256) {
                let proj_dir = entry.path();
                if !fs::symlink_metadata(&proj_dir)
                    .is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
                {
                    continue;
                }
                let candidate = proj_dir.join(&target_name);
                if fs::symlink_metadata(&candidate)
                    .is_ok_and(|m| !profiles::is_link(&m) && m.is_file())
                {
                    return Some((crate::harvest::Harness::Claude, candidate));
                }
            }
            None
        }
        ShimTool::Gemini | ShimTool::Grok => None,
    }
}

fn harvest_rollover_context(
    tool: ShimTool,
    source_cfg_canon: &Path,
    session_id: &str,
    max_bytes: usize,
) -> Option<String> {
    if max_bytes < 512 {
        return None;
    }
    let (harness, transcript_path) =
        find_session_transcript_in_profile(tool, source_cfg_canon, session_id)?;
    let file_bytes = fs::symlink_metadata(&transcript_path).ok()?.len();
    let account_key = format!("shim-rollover:{}", tool.provider_key());
    let source = crate::harvest::ProfileSource {
        harness,
        account_key: account_key.clone(),
        account_label: "Previous account profile".into(),
        config_root: source_cfg_canon.to_path_buf(),
        env_home: source_cfg_canon.to_path_buf(),
    };
    let live = crate::harvest::LiveSession {
        harness,
        account_key,
        account_label: "Previous account profile".into(),
        session_id: session_id.to_string(),
        workspace: None,
        project_name: String::new(),
        title: String::new(),
        last_active_ms: 0,
        transcript_path,
        source_config_root: source_cfg_canon.to_path_buf(),
        file_bytes,
    };
    let opts = crate::harvest::HarvestOptions {
        include_git_state: false,
        include_project_docs: false,
        include_checkpoint: true,
        include_artifacts: true,
        include_tool_trail: true,
        max_turns: 16,
    };
    let harvested =
        crate::harvest::harvest_context_with_options(&[source], &live, crate::now_ms(), &opts)
            .ok()?;
    if harvested.included_turns == 0
        && !harvested.has_checkpoint
        && harvested.files_touched.is_empty()
        && harvested.artifacts_included.is_empty()
    {
        return None;
    }
    let compacted = crate::harvest::compact_context_for_window(&harvested, 10_000);
    let trimmed = compacted.markdown.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() <= max_bytes {
        Some(trimmed.to_string())
    } else {
        let clipped = truncate_utf8_bytes(trimmed, max_bytes.saturating_sub(32));
        Some(format!("{clipped}\n[…truncated for CLI arg limit]"))
    }
}

fn build_rollover_prompt(
    tool: ShimTool,
    source_cfg_canon: &Path,
    session_id: &str,
    safe_dest_label: &str,
    orig_prompt: &str,
) -> String {
    let header = format!(
        "[Trogdor automatic account rollover: prior {} session '{}' belonged to another local account profile and could not be resumed directly on '{}'. Continue seamlessly in this fresh session on '{}'.]",
        tool.display_name(),
        session_id,
        safe_dest_label,
        safe_dest_label
    );
    let budget = MAX_SHIM_ROLLOVER_COMBINED_PROMPT_BYTES
        .saturating_sub(orig_prompt.len())
        .saturating_sub(header.len())
        .saturating_sub(64)
        .min(MAX_SHIM_ROLLOVER_HANDOFF_BYTES);

    if let Some(ctx) = harvest_rollover_context(tool, source_cfg_canon, session_id, budget) {
        format!("{header}\n\n{ctx}\n\n---\nCurrent user request:\n{orig_prompt}")
    } else {
        format!("{header}\n\n{orig_prompt}")
    }
}

fn is_known_cli_flag_not_prompt(s: &str) -> bool {
    let flag = s.split('=').next().unwrap_or(s);
    matches!(
        flag,
        "--conversation"
            | "--resume"
            | "-r"
            | "--output-format"
            | "--input-format"
            | "--model"
            | "-m"
            | "--effort"
            | "--mode"
            | "--dangerously-skip-permissions"
            | "--print-timeout"
            | "--settings"
            | "--sandbox"
            | "--add-dir"
            | "--agent"
            | "--project"
            | "--continue"
            | "-c"
            | "-y"
            | "--verbose"
            | "-v"
            | "--json"
            | "--include-partial-messages"
            | "--permission-mode"
            | "--allowedTools"
            | "--disallowedTools"
            | "--max-turns"
            | "--system-prompt"
            | "--append-system-prompt"
            | "--no-session-persistence"
            | "--fork-session"
            | "--mcp-config"
            | "--strict-mcp-config"
            | "--setting-sources"
            | "--debug"
            | "-d"
            | "--"
    )
}

fn has_stream_json_input_format(args: &[OsString]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let Some(s) = args[i].to_str() else {
            i += 1;
            continue;
        };
        if s == "--" {
            break;
        }
        if s == "--input-format" {
            if args
                .get(i + 1)
                .and_then(|v| v.to_str())
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("stream-json"))
            {
                return true;
            }
            i += 2;
            continue;
        }
        if let Some(val) = s.strip_prefix("--input-format=")
            && val.trim().eq_ignore_ascii_case("stream-json")
        {
            return true;
        }
        i += 1;
    }
    false
}

fn has_stream_json_output_format(args: &[OsString]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let Some(s) = args[i].to_str() else {
            i += 1;
            continue;
        };
        if s == "--" {
            break;
        }
        if s == "--output-format" {
            if args
                .get(i + 1)
                .and_then(|v| v.to_str())
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("stream-json"))
            {
                return true;
            }
            i += 2;
            continue;
        }
        if let Some(val) = s.strip_prefix("--output-format=")
            && val.trim().eq_ignore_ascii_case("stream-json")
        {
            return true;
        }
        i += 1;
    }
    false
}

fn has_claude_print_flag(args: &[OsString]) -> bool {
    for arg in args {
        let Some(s) = arg.to_str() else {
            continue;
        };
        if s == "--" {
            break;
        }
        if matches!(s, "-p" | "--print") || s.starts_with("-p=") || s.starts_with("--print=") {
            return true;
        }
    }
    false
}

fn has_codex_exec_json_output(args: &[OsString]) -> bool {
    let mut saw_exec = false;
    let mut saw_json = false;
    let mut i = 0;
    while i < args.len() {
        let Some(s) = args[i].to_str() else {
            i += 1;
            continue;
        };
        if s == "--" {
            break;
        }
        if codex_flag_takes_value(s) {
            i += 2;
            continue;
        }
        if s == "exec" {
            saw_exec = true;
        } else if s == "--json" {
            saw_json = true;
        }
        i += 1;
    }
    saw_exec && saw_json
}

fn is_supported_headless_json_turn(tool: ShimTool, args: &[OsString]) -> bool {
    if has_stream_json_input_format(args) {
        return false;
    }
    match tool {
        ShimTool::Antigravity | ShimTool::Gemini => has_stream_json_output_format(args),
        ShimTool::Claude => has_stream_json_output_format(args) && has_claude_print_flag(args),
        ShimTool::Codex => has_codex_exec_json_output(args),
        // Maestro enforces strict nativeSessionBinding for Grok; keep Grok fail-closed.
        ShimTool::Grok => false,
    }
}

fn maestro_supports_native_rollover<F>(get_env: &F) -> bool
where
    F: Fn(&str) -> Option<OsString>,
{
    get_env("MAESTRO_SESSION_ROLLOVER")
        .and_then(|v| v.into_string().ok())
        .is_some_and(|v| v.trim() == "1")
}

fn is_allowed_store_profile_for_tool(
    path: &Path,
    store_profiles_canon: Option<&Path>,
    tool: ShimTool,
) -> bool {
    if is_store_profile_dir(path, store_profiles_canon) {
        return true;
    }
    let Some(profiles_dir) = store_profiles_canon else {
        return false;
    };
    let Some(parent) = path.parent() else {
        return false;
    };
    parent.parent() == Some(profiles_dir)
        && parent.file_name().and_then(OsStr::to_str) == Some(tool.provider_key())
        && path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|id| validate_id(id).is_ok())
}

fn is_allowed_profile_config_root(
    tool: ShimTool,
    data_dir: &Path,
    real_home_canon: &Path,
    cfg_canon: &Path,
) -> bool {
    let store_profiles_canon = data_dir.join("profiles").canonicalize().ok();
    let crew_homes_canon = real_home_canon.join(".crew-homes");
    match tool {
        ShimTool::Claude | ShimTool::Codex => {
            let native_dir = real_home_canon.join(tool.native_rel());
            let prefix = format!(".{}-", tool.provider_key());
            cfg_canon == native_dir
                || (cfg_canon.parent() == Some(real_home_canon)
                    && cfg_canon
                        .file_name()
                        .and_then(OsStr::to_str)
                        .is_some_and(|n| n.starts_with(&prefix) && n.len() > prefix.len()))
                || is_allowed_store_profile_for_tool(
                    cfg_canon,
                    store_profiles_canon.as_deref(),
                    tool,
                )
        }
        ShimTool::Antigravity | ShimTool::Grok | ShimTool::Gemini => {
            let env_canon = tool.env_home_from_config_root(cfg_canon);
            let allowed_home = env_canon == real_home_canon
                || is_single_direct_child_under(&env_canon, &crew_homes_canon)
                || is_allowed_store_profile_for_tool(
                    &env_canon,
                    store_profiles_canon.as_deref(),
                    tool,
                );
            allowed_home && cfg_canon == env_canon.join(tool.native_rel())
        }
    }
}

enum SessionAliasLookup {
    NotFound,
    Valid(MaestroSessionAlias, PathBuf),
    BrokenTarget,
}

fn lookup_session_alias(
    data_dir: &Path,
    tool: ShimTool,
    virtual_session_id: &str,
    real_home_canon: &Path,
) -> SessionAliasLookup {
    let Ok(Some(store)) = read_maestro_session_aliases(data_dir) else {
        return SessionAliasLookup::NotFound;
    };
    let key = maestro_session_alias_key(tool, virtual_session_id);
    let Some(alias) = store.aliases.get(&key).cloned() else {
        return SessionAliasLookup::NotFound;
    };
    if alias.tool != tool
        || alias.virtual_session_id != virtual_session_id
        || !is_safe_session_id(&alias.real_session_id)
    {
        return SessionAliasLookup::BrokenTarget;
    }
    if profiles::reject_symlink_ancestors(&alias.config_root, "Alias config_root").is_err() {
        return SessionAliasLookup::BrokenTarget;
    }
    let Ok(meta) = fs::symlink_metadata(&alias.config_root) else {
        return SessionAliasLookup::BrokenTarget;
    };
    if profiles::is_link(&meta) || !meta.is_dir() {
        return SessionAliasLookup::BrokenTarget;
    }
    let Ok(cfg_canon) = alias.config_root.canonicalize() else {
        return SessionAliasLookup::BrokenTarget;
    };
    if !is_allowed_profile_config_root(tool, data_dir, real_home_canon, &cfg_canon) {
        return SessionAliasLookup::BrokenTarget;
    }
    if !session_exists_in_profile(tool, &cfg_canon, &alias.real_session_id) {
        return SessionAliasLookup::BrokenTarget;
    }
    SessionAliasLookup::Valid(alias, cfg_canon)
}

fn codex_flag_takes_value(flag: &str) -> bool {
    matches!(
        flag,
        "-m" | "--model"
            | "-c"
            | "--config"
            | "-C"
            | "--cd"
            | "-i"
            | "--image"
            | "-s"
            | "--sandbox"
            | "-p"
            | "--profile"
            | "--add-dir"
            | "--color"
            | "--output-last-message"
            | "-o"
            | "--output-schema"
    )
}

/// Locate `(resume_idx, session_idx)` in Codex CLI arguments, skipping value-taking flags
/// before and after `resume`, stopping at `--`, and validating `is_safe_session_id`.
fn find_codex_resume_tokens(args: &[OsString], require_exec: bool) -> Option<(usize, usize)> {
    let mut saw_exec = false;
    let mut i = 0;
    while i < args.len() {
        let Some(s) = args[i].to_str() else {
            i += 1;
            continue;
        };
        if s == "--" {
            break;
        }
        if codex_flag_takes_value(s) {
            i += 2;
            continue;
        }
        if s.starts_with('-') {
            i += 1;
            continue;
        }
        if s == "exec" && !saw_exec {
            saw_exec = true;
            i += 1;
            continue;
        }
        if s == "resume" && (!require_exec || saw_exec) {
            let mut j = i + 1;
            while j < args.len() {
                let Some(cs) = args[j].to_str() else {
                    j += 1;
                    continue;
                };
                if cs == "--" {
                    break;
                }
                if codex_flag_takes_value(cs) {
                    j += 2;
                    continue;
                }
                if cs.starts_with('-') {
                    j += 1;
                    continue;
                }
                return is_safe_session_id(cs).then_some((i, j));
            }
            return None;
        }
        i += 1;
    }
    None
}

/// Replace ONLY the resumed session ID token in CLI arguments from `old_id` to `new_id`,
/// preserving all other flags and the prompt verbatim.
fn rewrite_args_replace_session_id(
    tool: ShimTool,
    args: &[OsString],
    old_id: &str,
    new_id: &str,
) -> Option<Vec<OsString>> {
    if !is_safe_session_id(old_id) || !is_safe_session_id(new_id) {
        return None;
    }
    match tool {
        ShimTool::Antigravity | ShimTool::Gemini | ShimTool::Claude => {
            let mut replaced = false;
            let mut out = Vec::with_capacity(args.len());
            let mut i = 0;
            let mut after_double_dash = false;
            while i < args.len() {
                if after_double_dash {
                    out.push(args[i].clone());
                    i += 1;
                    continue;
                }
                let Some(s) = args[i].to_str() else {
                    out.push(args[i].clone());
                    i += 1;
                    continue;
                };
                if s == "--" {
                    after_double_dash = true;
                    out.push(args[i].clone());
                    i += 1;
                    continue;
                }
                let is_resume_pair = match tool {
                    ShimTool::Antigravity => matches!(s, "--conversation" | "--resume" | "-r"),
                    ShimTool::Gemini | ShimTool::Claude => matches!(s, "--resume" | "-r"),
                    _ => false,
                };
                if is_resume_pair
                    && args
                        .get(i + 1)
                        .and_then(|v| v.to_str())
                        .is_some_and(|v| v.trim() == old_id)
                {
                    out.push(args[i].clone());
                    out.push(OsString::from(new_id));
                    replaced = true;
                    i += 2;
                    continue;
                }
                let eq_match: Option<(&'static str, &str)> = match tool {
                    ShimTool::Antigravity => s
                        .strip_prefix("--conversation=")
                        .map(|v| ("--conversation=", v))
                        .or_else(|| s.strip_prefix("--resume=").map(|v| ("--resume=", v)))
                        .or_else(|| s.strip_prefix("-r=").map(|v| ("-r=", v))),
                    ShimTool::Gemini | ShimTool::Claude => s
                        .strip_prefix("--resume=")
                        .map(|v| ("--resume=", v))
                        .or_else(|| s.strip_prefix("-r=").map(|v| ("-r=", v))),
                    _ => None,
                };
                if let Some((prefix, val)) = eq_match
                    && val.trim() == old_id
                {
                    out.push(OsString::from(format!("{prefix}{new_id}")));
                    replaced = true;
                    i += 1;
                    continue;
                }
                out.push(args[i].clone());
                i += 1;
            }
            replaced.then_some(out)
        }
        ShimTool::Codex => {
            let (_, s_idx) = find_codex_resume_tokens(args, true)?;
            if args.get(s_idx).and_then(|v| v.to_str()) != Some(old_id) {
                return None;
            }
            let mut out = args.to_vec();
            out[s_idx] = OsString::from(new_id);
            Some(out)
        }
        ShimTool::Grok => None,
    }
}

/// Rewrite Maestro headless JSON-stream CLI arguments so a cross-account session resume smoothly
/// rolls over into a fresh session on the destination account with carried-over bounded context.
/// Enabled for `Antigravity`, `Gemini`, `Codex`, and headless `Claude` (`--output-format stream-json`
/// without `--input-format stream-json` and with an inline prompt). `Grok` stays fail-closed.
fn rewrite_args_for_seamless_rollover(
    tool: ShimTool,
    args: &[OsString],
    arg_session_id: &str,
    source_cfg_canon: &Path,
    source_session_id: &str,
    safe_dest_label: &str,
) -> Option<Vec<OsString>> {
    if !is_supported_headless_json_turn(tool, args) {
        return None;
    }
    match tool {
        ShimTool::Antigravity | ShimTool::Gemini | ShimTool::Claude => {
            let mut stripped_resume = false;
            let mut saw_print_bool = false;
            let mut prompt_slot: Option<(usize, Option<&'static str>, String)> = None;
            let mut out = Vec::with_capacity(args.len());
            let mut i = 0;
            let mut after_double_dash = false;
            while i < args.len() {
                if after_double_dash {
                    if saw_print_bool
                        && prompt_slot.is_none()
                        && let Some(s) = args[i].to_str()
                        && !s.is_empty()
                        && s != "-"
                    {
                        prompt_slot = Some((out.len(), None, s.to_string()));
                    }
                    out.push(args[i].clone());
                    i += 1;
                    continue;
                }
                let Some(s) = args[i].to_str() else {
                    out.push(args[i].clone());
                    i += 1;
                    continue;
                };
                if s == "--" {
                    after_double_dash = true;
                    out.push(args[i].clone());
                    i += 1;
                    continue;
                }
                let is_resume_pair = match tool {
                    ShimTool::Antigravity => matches!(s, "--conversation" | "--resume" | "-r"),
                    ShimTool::Gemini | ShimTool::Claude => matches!(s, "--resume" | "-r"),
                    _ => false,
                };
                if is_resume_pair
                    && args
                        .get(i + 1)
                        .and_then(|v| v.to_str())
                        .is_some_and(|v| v.trim() == arg_session_id)
                {
                    stripped_resume = true;
                    i += 2;
                    continue;
                }
                let is_resume_eq = match tool {
                    ShimTool::Antigravity => s
                        .strip_prefix("--conversation=")
                        .or_else(|| s.strip_prefix("--resume="))
                        .or_else(|| s.strip_prefix("-r=")),
                    ShimTool::Gemini | ShimTool::Claude => s
                        .strip_prefix("--resume=")
                        .or_else(|| s.strip_prefix("-r=")),
                    _ => None,
                };
                if is_resume_eq.is_some_and(|v| v.trim() == arg_session_id) {
                    stripped_resume = true;
                    i += 1;
                    continue;
                }
                let is_prompt_flag = match tool {
                    ShimTool::Antigravity => matches!(s, "-p" | "--print" | "--prompt"),
                    ShimTool::Claude => matches!(s, "-p" | "--print"),
                    ShimTool::Gemini => matches!(s, "-p" | "--prompt"),
                    _ => false,
                };
                if is_prompt_flag {
                    if let Some(next_str) = args.get(i + 1).and_then(|v| v.to_str())
                        && !is_known_cli_flag_not_prompt(next_str)
                        && next_str != "-"
                    {
                        out.push(args[i].clone());
                        prompt_slot = Some((out.len(), None, next_str.to_string()));
                        out.push(args[i + 1].clone());
                        i += 2;
                        continue;
                    }
                    if matches!(s, "-p" | "--print")
                        && matches!(tool, ShimTool::Antigravity | ShimTool::Claude)
                    {
                        saw_print_bool = true;
                    }
                    out.push(args[i].clone());
                    i += 1;
                    continue;
                }
                let eq_prompt = matches!(tool, ShimTool::Antigravity | ShimTool::Gemini)
                    .then(|| s.strip_prefix("--prompt=").map(|v| ("--prompt=", v)))
                    .flatten()
                    .or_else(|| {
                        matches!(tool, ShimTool::Antigravity | ShimTool::Claude)
                            .then(|| s.strip_prefix("--print=").map(|v| ("--print=", v)))
                            .flatten()
                    })
                    .or_else(|| s.strip_prefix("-p=").map(|v| ("-p=", v)));
                if let Some((prefix, val)) = eq_prompt {
                    prompt_slot = Some((out.len(), Some(prefix), val.to_string()));
                    out.push(args[i].clone());
                    i += 1;
                    continue;
                }
                out.push(args[i].clone());
                i += 1;
            }
            if !stripped_resume {
                return None;
            }
            let (slot_idx, eq_prefix, orig_prompt) = prompt_slot?;
            let rewritten = build_rollover_prompt(
                tool,
                source_cfg_canon,
                source_session_id,
                safe_dest_label,
                &orig_prompt,
            );
            out[slot_idx] = match eq_prefix {
                Some(prefix) => OsString::from(format!("{prefix}{rewritten}")),
                None => OsString::from(rewritten),
            };
            Some(out)
        }
        ShimTool::Codex => {
            // Only rewrite non-interactive `codex exec ... --json ... resume <id> ... <prompt>` turns.
            let (r_idx, s_idx) = find_codex_resume_tokens(args, true)?;
            if args.get(s_idx).and_then(|v| v.to_str()) != Some(arg_session_id) {
                return None;
            }

            // Locate inline positional prompt after `session_idx`, ignoring flags & `-` stdin.
            let mut prompt_idx: Option<usize> = None;
            let mut k = s_idx + 1;
            let mut post_dash = false;
            while k < args.len() {
                let Some(s) = args[k].to_str() else {
                    k += 1;
                    continue;
                };
                if !post_dash {
                    if s == "--" {
                        post_dash = true;
                        k += 1;
                        continue;
                    }
                    if codex_flag_takes_value(s) {
                        k += 2;
                        continue;
                    }
                    if s.starts_with('-') {
                        k += 1;
                        continue;
                    }
                }
                if s != "-" && !s.is_empty() {
                    prompt_idx = Some(k);
                }
                k += 1;
            }
            let p_idx = prompt_idx?;
            let orig_prompt = args[p_idx].to_str()?;
            let rewritten = build_rollover_prompt(
                tool,
                source_cfg_canon,
                source_session_id,
                safe_dest_label,
                orig_prompt,
            );
            let mut out = Vec::with_capacity(args.len().saturating_sub(2));
            for (idx, arg) in args.iter().enumerate() {
                if idx == r_idx || idx == s_idx {
                    continue;
                }
                if idx == p_idx {
                    out.push(OsString::from(&rewritten));
                } else {
                    out.push(arg.clone());
                }
            }
            Some(out)
        }
        // Maestro enforces strict nativeSessionBinding for Grok; never silently strip resume.
        ShimTool::Grok => None,
    }
}

fn blocked_resume_message(
    tool: ShimTool,
    session_id: &str,
    safe_label: &str,
    in_maestro: bool,
) -> CrossAccountResumeOutcome {
    if in_maestro {
        CrossAccountResumeOutcome::Blocked(format!(
            "Trogdor shim: {} session '{}' belongs to another account, not '{}'. Open a New Tab or run Context -> Compact.",
            tool.display_name(),
            session_id,
            safe_label
        ))
    } else {
        CrossAccountResumeOutcome::Blocked(format!(
            "Trogdor shim: {} session '{}' belongs to another account profile and does not exist in '{}'. Start a new session on '{}', or run with TROGDOR_BYPASS_SHIM=1 to resume in your native profile.",
            tool.display_name(),
            session_id,
            safe_label,
            safe_label
        ))
    }
}

/// Resolve cross-account session resume in dual mode:
/// - **Option 1 (`in_maestro && native_rollover`):** Emit a single-line `maestro_session_rollover`
///   JSON control frame before `exec()`ing the real provider binary (zero wrapper overhead).
/// - **Option 2 (`in_maestro && !native_rollover`):** Use persistent session-ID aliasing +
///   field-scoped streaming JSON proxy so older Maestro builds never show resume-failed warnings.
/// - **Non-Maestro CLI / Grok / interactive turns:** Strictly fail-closed.
#[allow(clippy::too_many_arguments)]
fn resolve_cross_account_resume(
    tool: ShimTool,
    data_dir: &Path,
    real_home_canon: &Path,
    dest_account_key: &str,
    dest_cfg_canon: &Path,
    dest_label: &str,
    args: &[OsString],
    in_maestro: bool,
    native_rollover: bool,
) -> CrossAccountResumeOutcome {
    let Some(requested_id) = extract_resumed_session_id(tool, args) else {
        return CrossAccountResumeOutcome::Proceed;
    };
    let safe_label = dest_label
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect::<String>();

    // Step A: Check existing alias FIRST (handles steady-state B, chained B->C, bounce-back B->A,
    // and seamless Option 2 -> Option 1 upgrades). If a persisted alias exists for (tool, requested_id)
    // but its target profile or real_session_id is missing/invalid on disk, fail closed — NEVER fall
    // through to Step B where stale Account A would silently resurrect old context.
    if in_maestro {
        match lookup_session_alias(data_dir, tool, &requested_id, real_home_canon) {
            SessionAliasLookup::BrokenTarget => {
                return blocked_resume_message(tool, &requested_id, &safe_label, true);
            }
            SessionAliasLookup::Valid(alias, alias_cfg_canon) => {
                if alias_cfg_canon == dest_cfg_canon {
                    if is_supported_headless_json_turn(tool, args)
                        && let Some(rewritten_args) = rewrite_args_replace_session_id(
                            tool,
                            args,
                            &requested_id,
                            &alias.real_session_id,
                        )
                    {
                        if native_rollover {
                            return CrossAccountResumeOutcome::NativeRollover {
                                rewritten_args,
                                handshake: NativeRolloverHandshake {
                                    previous_session_id: requested_id,
                                    to_account: safe_label,
                                },
                            };
                        }
                        return CrossAccountResumeOutcome::AliasedProxy {
                            rewritten_args,
                            proxy: AliasedStreamProxyPlan {
                                tool,
                                virtual_session_id: requested_id,
                                known_real_session_id: Some(alias.real_session_id),
                                dest_account_key: dest_account_key.to_string(),
                                dest_cfg_canon: dest_cfg_canon.to_path_buf(),
                            },
                        };
                    }
                    return blocked_resume_message(tool, &requested_id, &safe_label, true);
                } else {
                    // Chained rollover (B->C) or bounce-back (B->A): harvest from latest real session on B.
                    if let Some(rewritten_args) = rewrite_args_for_seamless_rollover(
                        tool,
                        args,
                        &requested_id,
                        &alias_cfg_canon,
                        &alias.real_session_id,
                        &safe_label,
                    ) {
                        if native_rollover {
                            return CrossAccountResumeOutcome::NativeRollover {
                                rewritten_args,
                                handshake: NativeRolloverHandshake {
                                    previous_session_id: requested_id,
                                    to_account: safe_label,
                                },
                            };
                        }
                        return CrossAccountResumeOutcome::AliasedProxy {
                            rewritten_args,
                            proxy: AliasedStreamProxyPlan {
                                tool,
                                virtual_session_id: requested_id,
                                known_real_session_id: None,
                                dest_account_key: dest_account_key.to_string(),
                                dest_cfg_canon: dest_cfg_canon.to_path_buf(),
                            },
                        };
                    }
                    return blocked_resume_message(tool, &requested_id, &safe_label, true);
                }
            }
            SessionAliasLookup::NotFound => {}
        }
    }

    // Step B: No applicable alias yet — check destination profile first (zero wrapper overhead).
    if session_exists_in_profile(tool, dest_cfg_canon, &requested_id) {
        return CrossAccountResumeOutcome::Proceed;
    }
    let others = candidate_other_profile_roots(tool, data_dir, real_home_canon, dest_cfg_canon);
    let Some(source_cfg_canon) = others
        .into_iter()
        .find(|other| session_exists_in_profile(tool, other, &requested_id))
    else {
        return CrossAccountResumeOutcome::Proceed;
    };

    if in_maestro
        && let Some(rewritten_args) = rewrite_args_for_seamless_rollover(
            tool,
            args,
            &requested_id,
            &source_cfg_canon,
            &requested_id,
            &safe_label,
        )
    {
        if native_rollover {
            return CrossAccountResumeOutcome::NativeRollover {
                rewritten_args,
                handshake: NativeRolloverHandshake {
                    previous_session_id: requested_id,
                    to_account: safe_label,
                },
            };
        }
        return CrossAccountResumeOutcome::AliasedProxy {
            rewritten_args,
            proxy: AliasedStreamProxyPlan {
                tool,
                virtual_session_id: requested_id,
                known_real_session_id: None,
                dest_account_key: dest_account_key.to_string(),
                dest_cfg_canon: dest_cfg_canon.to_path_buf(),
            },
        };
    }

    blocked_resume_message(tool, &requested_id, &safe_label, in_maestro)
}

fn format_maestro_rollover_control_frame(previous_session_id: &str, to_account: &str) -> String {
    serde_json::json!({
        "type": "maestro_session_rollover",
        "version": 1,
        "previous_session_id": previous_session_id,
        "to_account": to_account,
    })
    .to_string()
}

struct AliasStreamRewriter {
    tool: ShimTool,
    virtual_session_id: String,
    active_real_session_id: Option<String>,
    needs_persist: bool,
}

impl AliasStreamRewriter {
    fn new(
        tool: ShimTool,
        virtual_session_id: String,
        known_real_session_id: Option<String>,
    ) -> Self {
        let needs_persist = known_real_session_id.is_none();
        Self {
            tool,
            virtual_session_id,
            active_real_session_id: known_real_session_id,
            needs_persist,
        }
    }

    /// Inspect a single stdout line (without exceeding `MAX_PROXY_JSON_LINE_BYTES`).
    /// Returns `Some(rewritten_bytes)` only when a valid JSON object's allowlisted provider
    /// session-ID field was rewritten. Invokes `on_capture` at most once on the first valid
    /// `new_real_id` sighting in rollover mode.
    fn rewrite_line<F>(&mut self, raw_line: &[u8], mut on_capture: F) -> Option<Vec<u8>>
    where
        F: FnMut(&str),
    {
        let has_nl = raw_line.ends_with(b"\n");
        let trimmed = raw_line
            .strip_suffix(b"\n")
            .unwrap_or(raw_line)
            .strip_suffix(b"\r")
            .unwrap_or_else(|| raw_line.strip_suffix(b"\n").unwrap_or(raw_line));
        if trimmed.is_empty() || !trimmed.trim_ascii_start().starts_with(b"{") {
            return None;
        }
        let mut val: serde_json::Value = serde_json::from_slice(trimmed).ok()?;
        let obj = val.as_object_mut()?;

        let mut mutated = false;
        let mut captured_now: Option<String> = None;

        let mut inspect_field = |slot: &mut serde_json::Value| {
            let Some(current) = slot.as_str() else {
                return;
            };
            if !is_safe_session_id(current) {
                return;
            }
            if self.active_real_session_id.is_none() {
                self.active_real_session_id = Some(current.to_string());
                if self.needs_persist {
                    self.needs_persist = false;
                    captured_now = Some(current.to_string());
                }
            }
            if self.active_real_session_id.as_deref() == Some(current)
                && current != self.virtual_session_id
            {
                *slot = serde_json::Value::String(self.virtual_session_id.clone());
                mutated = true;
            }
        };

        match self.tool {
            ShimTool::Antigravity => {
                if let Some(v) = obj.get_mut("conversation_id") {
                    inspect_field(v);
                }
                if let Some(v) = obj.get_mut("session_id") {
                    inspect_field(v);
                }
                let nested_key = match obj.get("event").and_then(serde_json::Value::as_str) {
                    Some("step_update") => Some("step_update"),
                    Some("result") => Some("result"),
                    _ => None,
                };
                if let Some(key) = nested_key
                    && let Some(v) = obj
                        .get_mut(key)
                        .and_then(serde_json::Value::as_object_mut)
                        .and_then(|nested| nested.get_mut("conversation_id"))
                {
                    inspect_field(v);
                }
            }
            ShimTool::Codex => {
                if let Some(v) = obj.get_mut("thread_id") {
                    inspect_field(v);
                }
                if let Some(v) = obj.get_mut("session_id") {
                    inspect_field(v);
                }
                let is_session_meta =
                    obj.get("type").and_then(serde_json::Value::as_str) == Some("session_meta");
                if is_session_meta
                    && let Some(payload) = obj
                        .get_mut("payload")
                        .and_then(serde_json::Value::as_object_mut)
                    && let Some(v) = payload.get_mut("id")
                {
                    inspect_field(v);
                }
            }
            ShimTool::Gemini | ShimTool::Claude => {
                if let Some(v) = obj.get_mut("session_id") {
                    inspect_field(v);
                }
                if let Some(v) = obj.get_mut("sessionId") {
                    inspect_field(v);
                }
            }
            ShimTool::Grok => {}
        }

        if let Some(ref real_id) = captured_now {
            on_capture(real_id);
        }

        if !mutated {
            return None;
        }
        let mut out = serde_json::to_vec(&val).ok()?;
        if has_nl {
            out.push(b'\n');
        }
        Some(out)
    }
}

/// Stream `reader` line-by-line to `writer` with strict `MAX_PROXY_JSON_LINE_BYTES` (4 MiB) OOM
/// guard, immediate flush per line, and field-scoped session-ID rewriting.
/// Returns `true` when `writer` fails with `ErrorKind::BrokenPipe`.
fn stream_rewrite_aliased_stdout<R, W, F>(
    reader: R,
    writer: &mut W,
    rewriter: &mut AliasStreamRewriter,
    mut on_capture: F,
) -> bool
where
    R: Read,
    W: Write,
    F: FnMut(&str),
{
    let mut br = BufReader::new(reader);
    let mut line_buf: Vec<u8> = Vec::with_capacity(4096);
    let mut passthrough_oversized = false;
    let mut broken_pipe = false;

    loop {
        let chunk = match br.fill_buf() {
            Ok(buf) => buf,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        if chunk.is_empty() {
            if !line_buf.is_empty() {
                let write_res = match rewriter.rewrite_line(&line_buf, &mut on_capture) {
                    Some(rewritten) => writer.write_all(&rewritten),
                    None => writer.write_all(&line_buf),
                };
                line_buf.clear();
                if let Err(err) = write_res.and_then(|()| writer.flush()) {
                    broken_pipe = err.kind() == std::io::ErrorKind::BrokenPipe;
                }
            }
            break;
        }

        let (take_len, found_nl) = match chunk.iter().position(|&b| b == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (chunk.len(), false),
        };

        if passthrough_oversized {
            if let Err(err) = writer
                .write_all(&chunk[..take_len])
                .and_then(|()| writer.flush())
            {
                broken_pipe = err.kind() == std::io::ErrorKind::BrokenPipe;
                break;
            }
            if found_nl {
                passthrough_oversized = false;
            }
            br.consume(take_len);
            continue;
        }

        if line_buf.len().saturating_add(take_len) > MAX_PROXY_JSON_LINE_BYTES {
            if !line_buf.is_empty() {
                if let Err(err) = writer.write_all(&line_buf) {
                    broken_pipe = err.kind() == std::io::ErrorKind::BrokenPipe;
                    break;
                }
                line_buf.clear();
            }
            if let Err(err) = writer
                .write_all(&chunk[..take_len])
                .and_then(|()| writer.flush())
            {
                broken_pipe = err.kind() == std::io::ErrorKind::BrokenPipe;
                break;
            }
            if !found_nl {
                passthrough_oversized = true;
            }
            br.consume(take_len);
            continue;
        }

        line_buf.extend_from_slice(&chunk[..take_len]);
        br.consume(take_len);

        if found_nl {
            let write_res = match rewriter.rewrite_line(&line_buf, &mut on_capture) {
                Some(rewritten) => writer.write_all(&rewritten),
                None => writer.write_all(&line_buf),
            };
            line_buf.clear();
            if let Err(err) = write_res.and_then(|()| writer.flush()) {
                broken_pipe = err.kind() == std::io::ErrorKind::BrokenPipe;
                break;
            }
        }
    }

    broken_pipe
}

#[cfg(unix)]
static PROXY_CHILD_PID: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
#[cfg(unix)]
static PENDING_PROXY_SIGNAL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[cfg(unix)]
#[inline]
unsafe fn proxy_errno_ptr() -> Option<*mut libc::c_int> {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        Some(unsafe { libc::__error() })
    }
    #[cfg(target_os = "linux")]
    {
        Some(unsafe { libc::__errno_location() })
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux"
    )))]
    {
        None
    }
}

#[cfg(unix)]
extern "C" fn forward_proxy_signal(sig: libc::c_int) {
    use std::sync::atomic::Ordering;
    let pid = PROXY_CHILD_PID.load(Ordering::Acquire);
    if pid > 0 {
        unsafe {
            let err_ptr = proxy_errno_ptr();
            let saved_errno = err_ptr.map(|p| *p);
            libc::kill(pid, sig);
            if let (Some(p), Some(saved)) = (err_ptr, saved_errno) {
                *p = saved;
            }
        }
    } else {
        PENDING_PROXY_SIGNAL.store(sig, Ordering::Release);
    }
}

#[cfg(unix)]
struct ProxySignalGuard {
    old_term: Option<libc::sigaction>,
    old_int: Option<libc::sigaction>,
}

#[cfg(unix)]
impl ProxySignalGuard {
    fn install() -> Self {
        use std::sync::atomic::Ordering;
        PROXY_CHILD_PID.store(0, Ordering::SeqCst);
        PENDING_PROXY_SIGNAL.store(0, Ordering::SeqCst);
        let mut sa: libc::sigaction = unsafe { std::mem::zeroed() };
        sa.sa_sigaction = forward_proxy_signal as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        unsafe {
            libc::sigemptyset(&mut sa.sa_mask);
        }
        let mut old_term: libc::sigaction = unsafe { std::mem::zeroed() };
        let term_ok = unsafe { libc::sigaction(libc::SIGTERM, &sa, &mut old_term) == 0 };
        let mut old_int: libc::sigaction = unsafe { std::mem::zeroed() };
        let int_ok = unsafe { libc::sigaction(libc::SIGINT, &sa, &mut old_int) == 0 };
        Self {
            old_term: term_ok.then_some(old_term),
            old_int: int_ok.then_some(old_int),
        }
    }

    fn bind_child(&self, child_pid: u32) {
        use std::sync::atomic::Ordering;
        if let Ok(pid_i32) = i32::try_from(child_pid)
            && pid_i32 > 0
        {
            PROXY_CHILD_PID.store(pid_i32, Ordering::SeqCst);
            let pending = PENDING_PROXY_SIGNAL.swap(0, Ordering::SeqCst);
            if pending > 0 {
                unsafe {
                    libc::kill(pid_i32, pending);
                }
            }
        }
    }

    fn unbind_child(&self) {
        use std::sync::atomic::Ordering;
        PROXY_CHILD_PID.store(0, Ordering::SeqCst);
    }
}

#[cfg(unix)]
impl Drop for ProxySignalGuard {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        PROXY_CHILD_PID.store(0, Ordering::SeqCst);
        PENDING_PROXY_SIGNAL.store(0, Ordering::SeqCst);
        if let Some(old) = self.old_term {
            unsafe {
                libc::sigaction(libc::SIGTERM, &old, std::ptr::null_mut());
            }
        }
        if let Some(old) = self.old_int {
            unsafe {
                libc::sigaction(libc::SIGINT, &old, std::ptr::null_mut());
            }
        }
    }
}

fn terminate_proxy_child(child: &mut std::process::Child) -> Option<std::process::ExitStatus> {
    #[cfg(unix)]
    {
        if let Ok(pid) = i32::try_from(child.id())
            && pid > 0
        {
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
        }
        for _ in 0..30 {
            match child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(_) => break,
            }
        }
        let _ = child.kill();
        None
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
        None
    }
}

fn run_aliased_stream_proxy(
    data_dir: &Path,
    real_bin: &Path,
    mut cmd: Command,
    plan: AliasedStreamProxyPlan,
) -> u8 {
    cmd.stdin(Stdio::inherit())
        .stderr(Stdio::inherit())
        .stdout(Stdio::piped());

    #[cfg(unix)]
    let sig_guard = ProxySignalGuard::install();

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            eprintln!(
                "Trogdor shim: failed to start {}: {err}",
                real_bin.display()
            );
            return 126;
        }
    };

    #[cfg(unix)]
    sig_guard.bind_child(child.id());

    let broken_pipe = if let Some(child_stdout) = child.stdout.take() {
        let mut rewriter = AliasStreamRewriter::new(
            plan.tool,
            plan.virtual_session_id.clone(),
            plan.known_real_session_id.clone(),
        );
        let stdout = std::io::stdout();
        let mut stdout_lock = stdout.lock();
        stream_rewrite_aliased_stdout(child_stdout, &mut stdout_lock, &mut rewriter, |real_id| {
            let _ = upsert_maestro_session_alias(
                data_dir,
                MaestroSessionAlias {
                    tool: plan.tool,
                    virtual_session_id: plan.virtual_session_id.clone(),
                    real_session_id: real_id.to_string(),
                    account_key: plan.dest_account_key.clone(),
                    config_root: plan.dest_cfg_canon.clone(),
                    updated_at_ms: crate::now_ms(),
                },
            );
        })
    } else {
        false
    };

    let early_status = if broken_pipe {
        terminate_proxy_child(&mut child)
    } else {
        None
    };

    let status = match early_status {
        Some(s) => s,
        None => loop {
            match child.wait() {
                Ok(s) => break s,
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    #[cfg(unix)]
                    sig_guard.unbind_child();
                    eprintln!(
                        "Trogdor shim: failed waiting for {}: {err}",
                        real_bin.display()
                    );
                    return 1;
                }
            }
        },
    };

    #[cfg(unix)]
    sig_guard.unbind_child();

    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(code) = status.code() {
            return code.clamp(0, 255) as u8;
        }
        if let Some(sig) = status.signal() {
            return 128u8.saturating_add(sig.clamp(0, 127) as u8);
        }
        1
    }
    #[cfg(not(unix))]
    {
        status.code().unwrap_or(1).clamp(0, 255) as u8
    }
}

const EPHEMERAL_PROXY_CA_VARS: &[&str] = &[
    "SSL_CERT_FILE",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
    "AWS_CA_BUNDLE",
    "GIT_SSL_CAINFO",
    "GRPC_DEFAULT_SSL_ROOTS_FILE_PATH",
    "NODE_EXTRA_CA_CERTS",
    "PIP_CERT",
    "NPM_CONFIG_CAFILE",
    "npm_config_cafile",
];

const LOOPBACK_PROXY_VARS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "GRPC_PROXY_EXP",
];

fn is_dead_ephemeral_proxy_cert_path(val: &OsStr) -> bool {
    let path = Path::new(val);
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    name.starts_with("proxy_cert_") && name.ends_with(".pem") && fs::symlink_metadata(path).is_err()
}

fn is_loopback_proxy_url(val: &OsStr) -> bool {
    let Some(raw) = val.to_str().map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let parsed = if raw.contains("://") {
        reqwest::Url::parse(raw)
    } else {
        reqwest::Url::parse(&format!("http://{raw}"))
    };
    let Ok(url) = parsed else {
        return false;
    };
    matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

/// Strip dead ephemeral Antigravity sandbox CA cert overrides (`proxy_cert_*.pem` missing on disk)
/// together with paired loopback proxy variables (`127.0.0.1`, `localhost`, `[::1]`).
/// Live certs and non-loopback corporate proxies are never touched.
fn scrub_dead_ephemeral_proxy_env<F>(cmd: &mut Command, get_env: &F)
where
    F: Fn(&str) -> Option<OsString>,
{
    let mut saw_dead_ephemeral_cert = false;
    for key in EPHEMERAL_PROXY_CA_VARS {
        if get_env(key)
            .as_deref()
            .is_some_and(is_dead_ephemeral_proxy_cert_path)
        {
            cmd.env_remove(key);
            saw_dead_ephemeral_cert = true;
        }
    }
    if saw_dead_ephemeral_cert {
        for key in LOOPBACK_PROXY_VARS {
            if get_env(key).as_deref().is_some_and(is_loopback_proxy_url) {
                cmd.env_remove(key);
            }
        }
    }
}

fn build_shim_command_with_attribution<F>(
    tool: ShimTool,
    data_dir: &Path,
    home: &Path,
    real_bin: &Path,
    args: &[OsString],
    depth: u8,
    get_env: &F,
) -> (Command, Option<String>, ResolvedTurnAttribution)
where
    F: Fn(&str) -> Option<OsString>,
{
    let mut cmd = Command::new(real_bin);
    cmd.args(args);
    cmd.env("TROGDOR_SHIM_DEPTH", depth.saturating_add(1).to_string());

    let maestro_agent_id = get_env("MAESTRO_CALLER_AGENT_ID")
        .and_then(|v| v.into_string().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| validate_maestro_agent_id(s).is_ok());
    let tab_id = get_env("MAESTRO_CALLER_TAB_ID").and_then(|v| v.into_string().ok());
    let query_source = get_env("MAESTRO_QUERY_SOURCE").and_then(|v| v.into_string().ok());

    let is_pinned_nested = depth > 0
        || get_env("TROGDOR_SHIM_PINNED_TOOL")
            .and_then(|v| v.into_string().ok())
            .is_some_and(|pinned| pinned == tool.provider_key());

    let make_attr = |account_key, account_label, config_root, blocked_error, exec_mode| {
        ResolvedTurnAttribution {
            agent_id: maestro_agent_id.clone(),
            tab_id: tab_id.clone(),
            query_source: query_source.clone(),
            account_key,
            account_label,
            config_root,
            blocked_error,
            suppress_turn_record: is_pinned_nested,
            exec_mode,
        }
    };

    let native_rollover = maestro_agent_id.is_some() && maestro_supports_native_rollover(get_env);
    let real_home_canon = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());

    let rebuild_cmd_with_args = |effective_args: &[OsString]| -> Command {
        let mut c = Command::new(real_bin);
        c.args(effective_args);
        c.env("TROGDOR_SHIM_DEPTH", depth.saturating_add(1).to_string());
        scrub_dead_ephemeral_proxy_env(&mut c, get_env);
        reset_cross_tool_managed_home(&mut c, tool, &real_home_canon, get_env);
        if let Some(agent_id) = maestro_agent_id.as_deref() {
            c.env("TROGDOR_MAESTRO_AGENT_ID", agent_id);
        } else {
            c.env_remove("TROGDOR_MAESTRO_AGENT_ID");
        }
        c
    };

    if is_truthy_env(get_env("TROGDOR_BYPASS_SHIM").as_deref())
        || is_truthy_env(get_env("TROGDOR_SHIM_BYPASS").as_deref())
    {
        return (
            cmd,
            None,
            make_attr(None, None, None, None, ShimExecMode::DirectExec),
        );
    }

    scrub_dead_ephemeral_proxy_env(&mut cmd, get_env);
    reset_cross_tool_managed_home(&mut cmd, tool, &real_home_canon, get_env);

    if let Some(agent_id) = maestro_agent_id.as_deref() {
        cmd.env("TROGDOR_MAESTRO_AGENT_ID", agent_id);
    } else {
        cmd.env_remove("TROGDOR_MAESTRO_AGENT_ID");
    }

    if caller_explicit_override(tool, &real_home_canon, get_env) {
        return (
            cmd,
            None,
            make_attr(None, None, None, None, ShimExecMode::DirectExec),
        );
    }

    if let Some(agent_id) = maestro_agent_id.as_deref()
        && let Some((target, env_canon, cfg_canon)) =
            resolve_valid_maestro_route(data_dir, home, agent_id, tool)
    {
        let mut exec_mode = ShimExecMode::DirectExec;
        match resolve_cross_account_resume(
            tool,
            data_dir,
            &real_home_canon,
            &target.account_key,
            &cfg_canon,
            &target.label,
            args,
            true,
            native_rollover,
        ) {
            CrossAccountResumeOutcome::Proceed => {}
            CrossAccountResumeOutcome::NativeRollover {
                rewritten_args,
                handshake,
            } => {
                cmd = rebuild_cmd_with_args(&rewritten_args);
                exec_mode = ShimExecMode::NativeRollover(handshake);
            }
            CrossAccountResumeOutcome::AliasedProxy {
                rewritten_args,
                proxy,
            } => {
                cmd = rebuild_cmd_with_args(&rewritten_args);
                exec_mode = ShimExecMode::AliasedProxy(proxy);
            }
            CrossAccountResumeOutcome::Blocked(mismatch_err) => {
                return (
                    cmd,
                    None,
                    make_attr(
                        Some(target.account_key),
                        Some(target.label),
                        Some(cfg_canon),
                        Some(mismatch_err),
                        ShimExecMode::DirectExec,
                    ),
                );
            }
        }
        if let Err(err) =
            configure_profile_environment(&mut cmd, tool, &env_canon, &real_home_canon, get_env)
        {
            return (
                rebuild_cmd_with_args(args),
                Some(format!(
                    "Trogdor shim warning: could not initialize isolated profile for {} ({err}); running native {}. Set TROGDOR_BYPASS_SHIM=1 to bypass.",
                    tool.binary_name(),
                    tool.binary_name()
                )),
                make_attr(
                    Some(format!("native:{}", tool.provider_key())),
                    Some("Native profile".to_string()),
                    Some(real_home_canon.join(tool.native_rel())),
                    None,
                    ShimExecMode::DirectExec,
                ),
            );
        }
        cmd.env("TROGDOR_SHIM_PINNED_TOOL", tool.provider_key());
        cmd.env("TROGDOR_SHIM_ACCOUNT", &target.account_key);
        return (
            cmd,
            None,
            make_attr(
                Some(target.account_key),
                Some(target.label),
                Some(cfg_canon),
                None,
                exec_mode,
            ),
        );
    }

    let native_attr = |exec_mode, blocked_error| {
        make_attr(
            Some(format!("native:{}", tool.provider_key())),
            Some("Native profile".to_string()),
            Some(real_home_canon.join(tool.native_rel())),
            blocked_error,
            exec_mode,
        )
    };

    let resolve_native_fallback = |mut native_cmd: Command| {
        if maestro_agent_id.is_some()
            && let Ok(native_cfg_canon) = real_home_canon.join(tool.native_rel()).canonicalize()
        {
            let native_key = format!("native:{}", tool.provider_key());
            match resolve_cross_account_resume(
                tool,
                data_dir,
                &real_home_canon,
                &native_key,
                &native_cfg_canon,
                "Native profile",
                args,
                true,
                native_rollover,
            ) {
                CrossAccountResumeOutcome::Proceed => {
                    return (
                        native_cmd,
                        None,
                        native_attr(ShimExecMode::DirectExec, None),
                    );
                }
                CrossAccountResumeOutcome::NativeRollover {
                    rewritten_args,
                    handshake,
                } => {
                    native_cmd = rebuild_cmd_with_args(&rewritten_args);
                    return (
                        native_cmd,
                        None,
                        native_attr(ShimExecMode::NativeRollover(handshake), None),
                    );
                }
                CrossAccountResumeOutcome::AliasedProxy {
                    rewritten_args,
                    proxy,
                } => {
                    native_cmd = rebuild_cmd_with_args(&rewritten_args);
                    return (
                        native_cmd,
                        None,
                        native_attr(ShimExecMode::AliasedProxy(proxy), None),
                    );
                }
                CrossAccountResumeOutcome::Blocked(mismatch_err) => {
                    return (
                        native_cmd,
                        None,
                        native_attr(ShimExecMode::DirectExec, Some(mismatch_err)),
                    );
                }
            }
        }
        (
            native_cmd,
            None,
            native_attr(ShimExecMode::DirectExec, None),
        )
    };

    let defaults = match read_defaults(data_dir) {
        Ok(Some(d)) => d,
        Ok(None) => return resolve_native_fallback(cmd),
        Err(err) => {
            return (
                cmd,
                Some(format!(
                    "Trogdor shim warning: could not read active-defaults.json ({err}); running native {}. Run 'trogdor shims clear' or set TROGDOR_BYPASS_SHIM=1.",
                    tool.binary_name()
                )),
                native_attr(ShimExecMode::DirectExec, None),
            );
        }
    };

    let Some(entry) = defaults.get(tool) else {
        return resolve_native_fallback(cmd);
    };

    let (env_canon, cfg_canon) = match validate_tool_default(data_dir, home, tool, entry) {
        Ok(pair) => pair,
        Err(err) => {
            return (
                cmd,
                Some(format!(
                    "Trogdor shim warning: saved default for {} is invalid ({err}); running native {}. Run 'trogdor shims clear {}' or set TROGDOR_BYPASS_SHIM=1.",
                    tool.binary_name(),
                    tool.binary_name(),
                    tool.binary_name()
                )),
                native_attr(ShimExecMode::DirectExec, None),
            );
        }
    };

    let mut exec_mode = ShimExecMode::DirectExec;
    match resolve_cross_account_resume(
        tool,
        data_dir,
        &real_home_canon,
        &entry.account_key,
        &cfg_canon,
        &entry.label,
        args,
        maestro_agent_id.is_some(),
        native_rollover,
    ) {
        CrossAccountResumeOutcome::Proceed => {}
        CrossAccountResumeOutcome::NativeRollover {
            rewritten_args,
            handshake,
        } => {
            cmd = rebuild_cmd_with_args(&rewritten_args);
            exec_mode = ShimExecMode::NativeRollover(handshake);
        }
        CrossAccountResumeOutcome::AliasedProxy {
            rewritten_args,
            proxy,
        } => {
            cmd = rebuild_cmd_with_args(&rewritten_args);
            exec_mode = ShimExecMode::AliasedProxy(proxy);
        }
        CrossAccountResumeOutcome::Blocked(mismatch_err) => {
            return (
                cmd,
                None,
                make_attr(
                    Some(entry.account_key.clone()),
                    Some(entry.label.clone()),
                    Some(cfg_canon),
                    Some(mismatch_err),
                    ShimExecMode::DirectExec,
                ),
            );
        }
    }

    if let Err(err) =
        configure_profile_environment(&mut cmd, tool, &env_canon, &real_home_canon, get_env)
    {
        return (
            rebuild_cmd_with_args(args),
            Some(format!(
                "Trogdor shim warning: could not initialize isolated profile for {} ({err}); running native {}. Run 'trogdor shims clear {}' or set TROGDOR_BYPASS_SHIM=1.",
                tool.binary_name(),
                tool.binary_name(),
                tool.binary_name()
            )),
            native_attr(ShimExecMode::DirectExec, None),
        );
    }

    cmd.env("TROGDOR_SHIM_PINNED_TOOL", tool.provider_key());
    cmd.env("TROGDOR_SHIM_ACCOUNT", &entry.account_key);
    (
        cmd,
        None,
        make_attr(
            Some(entry.account_key.clone()),
            Some(entry.label.clone()),
            Some(cfg_canon),
            None,
            exec_mode,
        ),
    )
}

/// Build the child `Command` for `trogdor shim <tool> -- [args...]`.
/// Never fails on missing/corrupt defaults (`INV-SHIM-05`): returns an optional sanitized stderr
/// warning and passes straight through to `real_bin`.
pub fn build_shim_command_with_env<F>(
    tool: ShimTool,
    data_dir: &Path,
    home: &Path,
    real_bin: &Path,
    args: &[OsString],
    depth: u8,
    get_env: F,
) -> (Command, Option<String>)
where
    F: Fn(&str) -> Option<OsString>,
{
    let (cmd, warning, _attribution) =
        build_shim_command_with_attribution(tool, data_dir, home, real_bin, args, depth, &get_env);
    (cmd, warning)
}

/// Apply a validated concrete profile to a child without changing provider defaults.
/// Shared by PATH shims and explicit account launches.
pub(crate) fn configure_profile_environment<F>(
    cmd: &mut Command,
    tool: ShimTool,
    env_canon: &Path,
    real_home_canon: &Path,
    get_env: &F,
) -> Result<()>
where
    F: Fn(&str) -> Option<OsString>,
{
    match tool {
        ShimTool::Claude => {
            // Preserve macOS Keychain default namespace ("Claude Code-credentials") for native ~/.claude.
            if env_canon == real_home_canon.join(ShimTool::Claude.native_rel()) {
                cmd.env_remove("CLAUDE_CONFIG_DIR");
            } else {
                cmd.env("CLAUDE_CONFIG_DIR", env_canon);
            }
            cmd.env_remove(TROGDOR_MANAGED_HOME_ENV)
                .env_remove(TROGDOR_MANAGED_TOOL_ENV);
        }
        ShimTool::Codex => {
            cmd.env("CODEX_HOME", env_canon);
            cmd.env_remove(TROGDOR_MANAGED_HOME_ENV)
                .env_remove(TROGDOR_MANAGED_TOOL_ENV);
        }
        ShimTool::Antigravity => {
            let is_isolated = env_canon != real_home_canon;
            if is_isolated {
                profiles::ensure_isolated_keychain(env_canon, Some(real_home_canon))?;
                cmd.env("HOME", env_canon)
                    .env("USERPROFILE", env_canon)
                    .env(TROGDOR_MANAGED_HOME_ENV, env_canon)
                    .env(TROGDOR_MANAGED_TOOL_ENV, tool.provider_key());
                inherit_host_toolchain_env(cmd, real_home_canon, get_env);
            } else {
                cmd.env_remove(TROGDOR_MANAGED_HOME_ENV)
                    .env_remove(TROGDOR_MANAGED_TOOL_ENV);
            }
            cmd.env("AGY_CONFIG_DIR", env_canon.join(".gemini/config"));
            cmd.env(
                "ANTIGRAVITY_APP_DATA_DIR",
                env_canon.join(".gemini/antigravity-cli"),
            );
            if antigravity_uses_file_token_storage(env_canon, Some(real_home_canon)) {
                cmd.env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");
            } else {
                cmd.env_remove("AGY_CLI_FORCE_FILE_TOKEN_STORAGE");
            }
        }
        ShimTool::Grok | ShimTool::Gemini => {
            if env_canon != real_home_canon {
                profiles::ensure_isolated_keychain(env_canon, Some(real_home_canon))?;
                cmd.env("HOME", env_canon)
                    .env("USERPROFILE", env_canon)
                    .env(TROGDOR_MANAGED_HOME_ENV, env_canon)
                    .env(TROGDOR_MANAGED_TOOL_ENV, tool.provider_key());
                inherit_host_toolchain_env(cmd, real_home_canon, get_env);
            } else {
                cmd.env_remove(TROGDOR_MANAGED_HOME_ENV)
                    .env_remove(TROGDOR_MANAGED_TOOL_ENV);
            }
        }
    }
    Ok(())
}

/// Maximum usable Unix domain socket path length (`sizeof(sockaddr_un.sun_path) - 1` on macOS).
#[cfg(unix)]
const MAX_UNIX_SOCKET_PATH_BYTES: usize = 103;

#[cfg(unix)]
fn is_short_unix_socket_path(path: &Path) -> bool {
    path.as_os_str().as_encoded_bytes().len() <= MAX_UNIX_SOCKET_PATH_BYTES
}

#[cfg(unix)]
fn is_non_symlink_unix_socket(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs::symlink_metadata(path).is_ok_and(|m| !profiles::is_link(&m) && m.file_type().is_socket())
}

#[cfg(unix)]
fn is_non_symlink_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
}

#[cfg(unix)]
fn resolve_host_docker_socket(real_home_canon: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    let home_candidates = [
        (
            real_home_canon.join(".docker"),
            real_home_canon.join(".docker/run"),
            real_home_canon.join(".docker/run/docker.sock"),
        ),
        (
            real_home_canon.join(".orbstack"),
            real_home_canon.join(".orbstack/run"),
            real_home_canon.join(".orbstack/run/docker.sock"),
        ),
        (
            real_home_canon.join(".colima"),
            real_home_canon.join(".colima/default"),
            real_home_canon.join(".colima/default/docker.sock"),
        ),
    ];
    for (top_dir, run_dir, candidate) in &home_candidates {
        if is_non_symlink_dir(top_dir)
            && is_non_symlink_dir(run_dir)
            && is_short_unix_socket_path(candidate)
            && is_non_symlink_unix_socket(candidate)
        {
            return Some(candidate.clone());
        }
    }
    // Docker Desktop installed (`.docker/run` exists) even if daemon is currently stopped:
    // pin to the short real-home socket so starting Docker mid-session never hits `sun_path` > 103
    // inside `Application Support/dev.Trogdor.Trogdor/profiles/<name>/.docker/run/docker.sock`.
    let docker_dir = real_home_canon.join(".docker");
    let docker_run_dir = docker_dir.join("run");
    let docker_desktop_sock = docker_run_dir.join("docker.sock");
    if is_non_symlink_dir(&docker_dir)
        && is_non_symlink_dir(&docker_run_dir)
        && is_short_unix_socket_path(&docker_desktop_sock)
    {
        return Some(docker_desktop_sock);
    }
    // Standard system fallback (`/var/run/docker.sock` is 20 bytes; on macOS it is a root-owned
    // symlink pointing to `~/.docker/run/docker.sock`).
    let var_sock = Path::new("/var/run/docker.sock");
    if fs::metadata(var_sock).is_ok_and(|m| m.file_type().is_socket()) {
        return Some(var_sock.to_path_buf());
    }
    None
}

/// Preserve host developer toolchain configuration (`GIT_CONFIG_GLOBAL`, `DOCKER_CONFIG`,
/// `DOCKER_HOST`, `RUSTUP_HOME`, `CARGO_HOME`) when `HOME` is overridden to an isolated
/// provider profile directory. Never touches provider credential variables or caller-set values.
pub(crate) fn inherit_host_toolchain_env<F>(cmd: &mut Command, real_home_canon: &Path, get_env: &F)
where
    F: Fn(&str) -> Option<OsString>,
{
    if !has_nonempty_env(get_env("GIT_CONFIG_GLOBAL").as_deref()) {
        let gitconfig = real_home_canon.join(".gitconfig");
        if fs::symlink_metadata(&gitconfig).is_ok_and(|m| !profiles::is_link(&m) && m.is_file()) {
            cmd.env("GIT_CONFIG_GLOBAL", gitconfig);
        }
    }
    if !has_nonempty_env(get_env("DOCKER_CONFIG").as_deref()) {
        let docker_dir = real_home_canon.join(".docker");
        if fs::symlink_metadata(&docker_dir).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir()) {
            cmd.env("DOCKER_CONFIG", docker_dir);
        }
    }
    #[cfg(unix)]
    if !has_nonempty_env(get_env("DOCKER_HOST").as_deref())
        && let Some(sock) = resolve_host_docker_socket(real_home_canon)
        && let Some(sock_str) = sock.to_str()
    {
        cmd.env("DOCKER_HOST", format!("unix://{sock_str}"));
    }
    if !has_nonempty_env(get_env("RUSTUP_HOME").as_deref()) {
        let rustup_dir = real_home_canon.join(".rustup");
        if fs::symlink_metadata(&rustup_dir).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir()) {
            cmd.env("RUSTUP_HOME", rustup_dir);
        }
    }
    if !has_nonempty_env(get_env("CARGO_HOME").as_deref()) {
        let cargo_dir = real_home_canon.join(".cargo");
        if fs::symlink_metadata(&cargo_dir).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir()) {
            cmd.env("CARGO_HOME", cargo_dir);
        }
    }
}

/// Hot-path shim execution (`trogdor shim <tool> -- [args...]`).
/// Never opens SQLite; returns exit code (`126` on loop depth, `127` if binary missing).
pub fn exec_shim(data_dir: &Path, tool_arg: &str, args: &[OsString]) -> u8 {
    let Some(tool) = ShimTool::parse(tool_arg) else {
        eprintln!(
            "Trogdor shim: unknown tool '{tool_arg}'. Supported: agy, claude, codex, grok, gemini."
        );
        return 2;
    };
    let depth: u8 = match std::env::var("TROGDOR_SHIM_DEPTH") {
        Err(_) => 0,
        Ok(raw) if raw.trim().is_empty() => 0,
        Ok(raw) => raw.trim().parse::<u8>().unwrap_or(MAX_SHIM_DEPTH),
    };
    if depth >= MAX_SHIM_DEPTH {
        eprintln!(
            "Trogdor shim: recursion depth limit ({MAX_SHIM_DEPTH}) exceeded for {}. Set TROGDOR_BYPASS_SHIM=1 to bypass.",
            tool.binary_name()
        );
        return 126;
    }
    let Some(home) = os_home_dir() else {
        eprintln!("Trogdor shim: could not locate user home directory.");
        return 1;
    };
    let path_env = std::env::var_os("PATH");
    let real_bin = match resolve_real_binary(tool, &home, path_env.as_deref()) {
        Ok(b) => b,
        Err(err) => {
            eprintln!("Trogdor shim: {err}");
            return 127;
        }
    };
    let (mut cmd, warning, attribution) =
        build_shim_command_with_attribution(tool, data_dir, &home, &real_bin, args, depth, &|k| {
            std::env::var_os(k)
        });
    if let Some(err) = attribution.blocked_error {
        eprintln!("{err}");
        return 2;
    }
    if let Some(msg) = warning {
        eprintln!("{msg}");
    }
    if !attribution.suppress_turn_record
        && let Some(agent_id) = attribution.agent_id
    {
        let record = MaestroTurnRecord {
            agent_id,
            tab_id: attribution.tab_id,
            query_source: attribution.query_source,
            tool,
            account_key: attribution.account_key,
            account_label: attribution.account_label,
            config_root: attribution.config_root,
            pid: std::process::id(),
            turn_started_at_ms: crate::now_ms(),
            turn_count: 1,
        };
        let _ = record_maestro_turn(data_dir, &record);
    }
    match attribution.exec_mode {
        ShimExecMode::AliasedProxy(plan) => {
            return run_aliased_stream_proxy(data_dir, &real_bin, cmd, plan);
        }
        ShimExecMode::NativeRollover(handshake) => {
            let frame = format_maestro_rollover_control_frame(
                &handshake.previous_session_id,
                &handshake.to_account,
            );
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            let _ = lock.write_all(frame.as_bytes());
            let _ = lock.write_all(b"\n");
            let _ = lock.flush();
        }
        ShimExecMode::DirectExec => {}
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        eprintln!("Trogdor shim: failed to exec {}: {err}", real_bin.display());
        126
    }
    #[cfg(not(unix))]
    {
        match cmd.status() {
            Ok(status) => status.code().unwrap_or(1).clamp(0, 255) as u8,
            Err(err) => {
                eprintln!(
                    "Trogdor shim: failed to start {}: {err}",
                    real_bin.display()
                );
                126
            }
        }
    }
}

fn posix_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn render_shim_script(
    tool: ShimTool,
    trogdor_bin: &Path,
    custom_data_dir: Option<&Path>,
) -> Result<String> {
    let bin_str = trogdor_bin
        .to_str()
        .context("Trogdor CLI path must be valid UTF-8.")?;
    let bin_quoted = posix_quote(bin_str);
    let data_flag = match custom_data_dir {
        Some(dir) => {
            let dir_str = dir
                .to_str()
                .context("Custom Trogdor data-dir path must be valid UTF-8.")?;
            format!("--data-dir {} ", posix_quote(dir_str))
        }
        None => String::new(),
    };
    let script = format!(
        "#!/bin/sh\n{SHIM_MAGIC_HEADER} {}\nexec {bin_quoted} {data_flag}shim {} -- \"$@\"\n",
        tool.binary_name(),
        tool.binary_name()
    );
    ensure!(
        script.len() <= 4096,
        "Rendered shim script exceeds maximum allowed size."
    );
    Ok(script)
}

fn rc_marker_block() -> String {
    format!(
        "{RC_MARKER_START}\nif [ -d \"$HOME/.trogdor/shims\" ]; then\n  case \"$PATH\" in\n    \"$HOME/.trogdor/shims\"|\"$HOME/.trogdor/shims:\"*) ;;\n    *) export PATH=\"$HOME/.trogdor/shims${{PATH:+:$PATH}}\" ;;\n  esac\nfi\n{RC_MARKER_END}\n"
    )
}

fn find_exact_marker_spans(existing: &str) -> Result<Option<(usize, usize)>> {
    let mut starts = Vec::new();
    let mut ends = Vec::new();
    let mut offset = 0;
    for chunk in existing.split_inclusive('\n') {
        let line = chunk.trim_end_matches(['\r', '\n']);
        if line == RC_MARKER_START {
            starts.push((offset, offset + chunk.len()));
        } else if line == RC_MARKER_END {
            ends.push((offset, offset + chunk.len()));
        }
        offset += chunk.len();
    }
    if offset < existing.len() {
        let line = existing[offset..].trim_end_matches(['\r', '\n']);
        if line == RC_MARKER_START {
            starts.push((offset, existing.len()));
        } else if line == RC_MARKER_END {
            ends.push((offset, existing.len()));
        }
    }
    match (starts.as_slice(), ends.as_slice()) {
        ([], []) => Ok(None),
        ([(s_start, _)], [(e_start, e_end)]) if e_start > s_start => Ok(Some((*s_start, *e_end))),
        _ => bail!(
            "Shell profile has unbalanced or duplicate Trogdor shim markers; refusing to edit automatically."
        ),
    }
}

fn upsert_rc_block(existing: &str) -> Result<String> {
    let block = rc_marker_block();
    match find_exact_marker_spans(existing)? {
        None => {
            let mut out = existing.to_string();
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&block);
            Ok(out)
        }
        Some((s, e_end)) => {
            let mut out = String::with_capacity(existing.len() + block.len());
            out.push_str(&existing[..s]);
            out.push_str(&block);
            out.push_str(&existing[e_end..]);
            Ok(out)
        }
    }
}

fn strip_rc_block(existing: &str) -> Result<Option<String>> {
    match find_exact_marker_spans(existing)? {
        None => Ok(None),
        Some((s, e_end)) => {
            let mut out = String::with_capacity(existing.len());
            out.push_str(&existing[..s]);
            out.push_str(&existing[e_end..]);
            Ok(Some(out))
        }
    }
}

/// Remove any existing Trogdor marker block and append a fresh front-precedence block at the very end
/// of the RC file so `~/.trogdor/shims` beats Homebrew, nvm, cargo, and `~/.local/bin` in new shells.
pub fn move_rc_block_to_end(existing: &str) -> Result<String> {
    let stripped = strip_rc_block(existing)?.unwrap_or_else(|| existing.to_string());
    let mut out = stripped;
    while out.ends_with("\n\n") {
        out.pop();
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&rc_marker_block());
    Ok(out)
}

fn atomic_replace_rc(path: &Path, content: &str, _preserve_mode: Option<u32>) -> Result<()> {
    let parent = path.parent().context("RC path has no parent directory.")?;
    let tmp = parent.join(format!(
        ".trogdor-rc.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(_preserve_mode.unwrap_or(0o644));
    }
    {
        use std::io::Write;
        let mut f = opts.open(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

fn acquire_shims_lock(home: &Path) -> Result<fs::File> {
    let root = home.join(".trogdor");
    ensure_private_dir(&root, "Trogdor shims root")?;
    let lock_path = root.join(".shims.lock");
    if let Ok(meta) = fs::symlink_metadata(&lock_path) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            ".shims.lock must not be a symbolic link."
        );
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(&lock_path)?;
    ensure!(
        file.metadata()?.is_file(),
        ".shims.lock must be a regular file."
    );
    file.lock_exclusive()?;
    Ok(file)
}

fn validate_trogdor_bin(trogdor_bin: &Path) -> Result<()> {
    ensure!(
        trogdor_bin.is_absolute() && is_executable_file(trogdor_bin),
        "Trogdor CLI binary is unavailable at {}.",
        trogdor_bin.display()
    );
    ensure!(
        !file_has_shim_magic(trogdor_bin),
        "Refusing to install shims pointing to another shim script."
    );
    Ok(())
}

/// Two-phase validated RC rewriter: validates EVERY target (symlink skip, ancestor symlink check,
/// bounded UTF-8 read, marker transform) BEFORE replacing ANY file on disk.
fn rewrite_rc_targets<F>(
    rc_targets: &[PathBuf],
    create_missing: bool,
    transform: F,
) -> Result<(Vec<PathBuf>, Vec<PathBuf>)>
where
    F: Fn(&str) -> Result<Option<String>>,
{
    let mut staged: Vec<(PathBuf, String, Option<u32>)> = Vec::new();
    let mut rc_skipped_symlinks = Vec::new();

    // Phase 1: Validate every RC target before writing anything.
    for rc in rc_targets {
        match fs::symlink_metadata(rc) {
            Ok(meta) if profiles::is_link(&meta) => {
                rc_skipped_symlinks.push(rc.clone());
                continue;
            }
            Ok(meta) => {
                ensure!(meta.is_file(), "RC target {} is not a file.", rc.display());
                profiles::reject_symlink_ancestors(rc, "Shell rc file")?;
                let raw = profiles::read_bounded(rc, MAX_RC_BYTES)?;
                let text = String::from_utf8(raw).context("Shell rc file is not valid UTF-8.")?;
                if let Some(next) = transform(&text)?
                    && next != text
                {
                    #[cfg(unix)]
                    let mode = {
                        use std::os::unix::fs::PermissionsExt;
                        Some(meta.permissions().mode() & 0o777)
                    };
                    #[cfg(not(unix))]
                    let mode = None;
                    staged.push((rc.clone(), next, mode));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !create_missing {
                    continue;
                }
                profiles::reject_symlink_ancestors(rc, "Shell rc file")?;
                if let Some(next) = transform("")? {
                    staged.push((rc.clone(), next, Some(0o644)));
                }
            }
            Err(e) => return Err(e.into()),
        }
    }

    // Phase 2: Commit staged replacements atomically (re-verifying symlink status right before rename).
    let mut rc_updated = Vec::new();
    for (rc, next, mode) in staged {
        if let Ok(meta) = fs::symlink_metadata(&rc)
            && profiles::is_link(&meta)
        {
            rc_skipped_symlinks.push(rc);
            continue;
        }
        atomic_replace_rc(&rc, &next, mode)?;
        rc_updated.push(rc);
    }

    Ok((rc_updated, rc_skipped_symlinks))
}

fn write_all_shim_scripts(
    home: &Path,
    trogdor_bin: &Path,
    custom_data_dir: Option<&Path>,
) -> Result<(PathBuf, Vec<PathBuf>)> {
    validate_trogdor_bin(trogdor_bin)?;
    let root = home.join(".trogdor");
    let dir = shims_dir(home);
    ensure_private_dir(&root, "Trogdor shims root")?;
    ensure_private_dir(&dir, "Trogdor shims directory")?;

    let mut shims_written = Vec::new();
    for tool in ShimTool::ALL {
        let script = render_shim_script(tool, trogdor_bin, custom_data_dir)?;
        let dst = dir.join(tool.binary_name());
        if let Ok(meta) = fs::symlink_metadata(&dst) {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "Refusing to overwrite symlinked file at {}.",
                dst.display()
            );
        }
        let tmp = dir.join(format!(
            ".{}.{}.{}.tmp",
            tool.binary_name(),
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        {
            use std::io::Write;
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o755);
            }
            let mut f = opts.open(&tmp)?;
            f.write_all(script.as_bytes())?;
            f.sync_all()?;
        }
        if let Err(e) = fs::rename(&tmp, &dst) {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        shims_written.push(dst);
    }
    Ok((dir, shims_written))
}

/// Install executable shims into `~/.trogdor/shims/` and optionally wire PATH into non-symlink shell rc files.
pub fn install_shims(
    home: &Path,
    trogdor_bin: &Path,
    custom_data_dir: Option<&Path>,
    rc_targets: &[PathBuf],
) -> Result<InstallReport> {
    ensure!(
        cfg!(unix),
        "System-wide PATH shims require macOS or Linux. Windows provider launches use native executables."
    );
    validate_trogdor_bin(trogdor_bin)?;
    let _lock = acquire_shims_lock(home)?;
    let (rc_updated, rc_skipped_symlinks) =
        rewrite_rc_targets(rc_targets, true, |text| upsert_rc_block(text).map(Some))?;
    let (dir, shims_written) = write_all_shim_scripts(home, trogdor_bin, custom_data_dir)?;

    Ok(InstallReport {
        shims_dir: dir,
        shims_written,
        rc_updated,
        rc_skipped_symlinks,
        path_snippet: path_export_snippet(),
    })
}

/// Ensure all 5 shims are installed and move the Trogdor PATH block to the very end of each
/// non-symlink shell profile so `~/.trogdor/shims` takes precedence over Homebrew / other bins.
pub fn repair_shim_path(
    home: &Path,
    trogdor_bin: &Path,
    custom_data_dir: Option<&Path>,
    rc_targets: &[PathBuf],
) -> Result<InstallReport> {
    ensure!(
        cfg!(unix),
        "System-wide PATH shims require macOS or Linux. Windows provider launches use native executables."
    );
    validate_trogdor_bin(trogdor_bin)?;
    let _lock = acquire_shims_lock(home)?;
    let (rc_updated, rc_skipped_symlinks) = rewrite_rc_targets(rc_targets, true, |text| {
        move_rc_block_to_end(text).map(Some)
    })?;
    let (dir, shims_written) = write_all_shim_scripts(home, trogdor_bin, custom_data_dir)?;

    Ok(InstallReport {
        shims_dir: dir,
        shims_written,
        rc_updated,
        rc_skipped_symlinks,
        path_snippet: path_export_snippet(),
    })
}

/// Remove Trogdor-authored shims from `~/.trogdor/shims/` and strip marker blocks from shell rc files.
pub fn uninstall_shims(home: &Path, rc_targets: &[PathBuf]) -> Result<UninstallReport> {
    let _lock = if home.join(".trogdor").exists() {
        Some(acquire_shims_lock(home)?)
    } else {
        None
    };
    let dir = shims_dir(home);
    let mut shims_removed = Vec::new();
    if dir.symlink_metadata().is_ok() {
        profiles::reject_symlink_ancestors(&dir, "Trogdor shims directory")?;
    }
    if let Ok(meta) = fs::symlink_metadata(&dir)
        && !profiles::is_link(&meta)
        && meta.is_dir()
    {
        for tool in ShimTool::ALL {
            let p = dir.join(tool.binary_name());
            if let Ok(m) = fs::symlink_metadata(&p)
                && !profiles::is_link(&m)
                && m.is_file()
                && file_has_shim_magic(&p)
            {
                fs::remove_file(&p)?;
                shims_removed.push(p);
            }
        }
        // Remove shims directory only if now empty (never delete unknown user files).
        if fs::read_dir(&dir).is_ok_and(|mut rd| rd.next().is_none()) {
            let _ = fs::remove_dir(&dir);
        }
    }

    let (rc_updated, rc_skipped_symlinks) = rewrite_rc_targets(rc_targets, false, strip_rc_block)?;

    Ok(UninstallReport {
        shims_removed,
        rc_updated,
        rc_skipped_symlinks,
    })
}

// Windows retains the shared profile selection shape but has no POSIX shell.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellKind {
    Zsh,
    Bash,
    Sh,
}

#[cfg(unix)]
fn is_trusted_shell_path(p: &Path) -> bool {
    const TRUSTED_DIRS: &[&str] = &[
        "/bin",
        "/usr/bin",
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/run/current-system/sw/bin",
    ];
    const TRUSTED_CANON_PREFIXES: &[&str] = &[
        "/bin/",
        "/usr/bin/",
        "/opt/homebrew/bin/",
        "/opt/homebrew/Cellar/",
        "/usr/local/bin/",
        "/usr/local/Cellar/",
        "/run/current-system/sw/bin/",
        "/nix/store/",
    ];
    let Some(parent) = p.parent().and_then(Path::to_str) else {
        return false;
    };
    if !TRUSTED_DIRS.contains(&parent) {
        return false;
    }
    let Ok(canon) = p.canonicalize() else {
        return false;
    };
    let Some(canon_str) = canon.to_str() else {
        return false;
    };
    TRUSTED_CANON_PREFIXES
        .iter()
        .any(|prefix| canon_str.starts_with(prefix))
}

#[cfg(unix)]
fn allowlisted_interactive_shell() -> Option<(PathBuf, ShellKind)> {
    let check = |p: &Path| -> Option<(PathBuf, ShellKind)> {
        if !p.is_absolute() || !is_trusted_shell_path(p) || !is_executable_file(p) {
            return None;
        }
        let name = p.file_name().and_then(OsStr::to_str)?;
        let kind = match name {
            "zsh" => ShellKind::Zsh,
            "bash" => ShellKind::Bash,
            "sh" => ShellKind::Sh,
            _ => return None,
        };
        Some((p.to_path_buf(), kind))
    };
    if let Some(env_shell) = std::env::var_os("SHELL").map(PathBuf::from)
        && let Some(matched) = check(&env_shell)
    {
        return Some(matched);
    }
    for fallback in [
        Path::new("/bin/zsh"),
        Path::new("/usr/bin/zsh"),
        Path::new("/bin/bash"),
        Path::new("/usr/bin/bash"),
        Path::new("/bin/sh"),
    ] {
        if let Some(matched) = check(fallback) {
            return Some(matched);
        }
    }
    None
}

fn diagnose_needs_path(home: &Path, tools: &[ToolShimStatus]) -> Option<String> {
    let rcs = default_rc_targets(home);
    let mut saw_symlink: Option<PathBuf> = None;
    let mut saw_unbalanced: Option<PathBuf> = None;
    let mut saw_unreadable: Option<PathBuf> = None;
    let mut saw_regular_rc = false;
    let mut saw_marker = false;

    for rc in &rcs {
        match fs::symlink_metadata(rc) {
            Ok(meta) if profiles::is_link(&meta) => {
                if saw_symlink.is_none() {
                    saw_symlink = Some(rc.clone());
                }
            }
            Ok(meta) if meta.is_file() => {
                saw_regular_rc = true;
                match profiles::read_bounded(rc, MAX_RC_BYTES)
                    .ok()
                    .and_then(|raw| String::from_utf8(raw).ok())
                {
                    Some(text) => match find_exact_marker_spans(&text) {
                        Ok(Some(_)) => saw_marker = true,
                        Ok(None) => {}
                        Err(_) => {
                            if saw_unbalanced.is_none() {
                                saw_unbalanced = Some(rc.clone());
                            }
                        }
                    },
                    None => {
                        if saw_unreadable.is_none() {
                            saw_unreadable = Some(rc.clone());
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if let Some(rc) = saw_unbalanced {
        let name = rc
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or("shell profile");
        return Some(format!(
            "~/{name} has unbalanced Trogdor shim markers — clean up duplicate lines manually."
        ));
    }
    if let Some(rc) = saw_unreadable {
        let name = rc
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or("shell profile");
        return Some(format!(
            "~/{name} is unreadable, oversized, or non-UTF-8 — add the PATH line manually."
        ));
    }
    if let Some(rc) = saw_symlink
        && !saw_regular_rc
    {
        let name = rc
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or("shell profile");
        return Some(format!(
            "~/{name} is a symlink — paste the PATH line into your dotfiles repo."
        ));
    }
    let missing_shims = tools.iter().any(|t| !t.shim_installed);
    if missing_shims {
        return Some(
            "Some shim scripts are missing in ~/.trogdor/shims. Use Fix PATH (or 'trogdor shims fix-path') to reinstall them."
                .to_string(),
        );
    }
    let shadowed_example = tools.iter().find_map(|t| match &t.path_state {
        PathResolutionState::Shadowed(p) if *p != shims_dir(home) => Some((t.tool, p.clone())),
        _ => None,
    });
    if !saw_marker {
        return Some(
            "~/.trogdor/shims is not in your shell profile yet. Use Fix PATH (or 'trogdor shims fix-path') to add it."
                .to_string(),
        );
    }
    if let Some((tool, blocker)) = shadowed_example {
        return Some(format!(
            "{} resolves to {} in this process. Check a new terminal with 'trogdor shims status'; use Fix PATH if shims still do not come first.",
            tool.binary_name(),
            blocker.display()
        ));
    }
    Some(
        "Shims are installed but not first on this process PATH. Open a new terminal and run 'trogdor shims status' to check shell routing."
            .to_string(),
    )
}

fn shell_path_configured(home: &Path) -> bool {
    // Do not evaluate user profiles or synthesize a PATH and call it live. Recognize only
    // our complete, current block at the end of every profile the installer targets.
    let block = rc_marker_block();
    let targets = default_rc_targets(home);
    !targets.is_empty()
        && targets.iter().all(|rc| {
            if !fs::symlink_metadata(rc).is_ok_and(|m| !profiles::is_link(&m) && m.is_file()) {
                return false;
            }
            let Some(text) = profiles::read_bounded(rc, MAX_RC_BYTES)
                .ok()
                .and_then(|raw| String::from_utf8(raw).ok())
            else {
                return false;
            };
            matches!(find_exact_marker_spans(&text), Ok(Some((start, end)))
                if text[start..end].trim_end() == block.trim_end()
                    && text[end..].trim().is_empty())
        })
}

/// Inspect live shim installation, PATH resolution, and active defaults across all 5 tools.
/// Only inspects files and the supplied PATH; never executes shell profiles.
pub fn inspect_status(data_dir: &Path, home: &Path, path_env: Option<&OsStr>) -> ShimSystemStatus {
    let dir = shims_dir(home);
    let dir_canon = dir.canonicalize().ok();
    let self_exe_canon = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    let (defaults, defaults_error) = match read_defaults(data_dir) {
        Ok(Some(d)) => (d, None),
        Ok(None) => (ActiveDefaults::empty(0), None),
        Err(err) => (
            ActiveDefaults::empty(0),
            Some(format!(
                "Saved defaults file is unreadable ({err}). Click Reset or run 'trogdor shims clear'."
            )),
        ),
    };

    let mut any_installed = false;
    let mut all_installed = true;
    let mut any_shadowed = false;
    let mut tools = Vec::with_capacity(ShimTool::ALL.len());

    for tool in ShimTool::ALL {
        let shim_path = dir.join(tool.binary_name());
        let shim_installed = fs::symlink_metadata(&shim_path).is_ok_and(|m| {
            !profiles::is_link(&m)
                && m.is_file()
                && is_executable_file(&shim_path)
                && file_has_shim_magic(&shim_path)
        });
        if shim_installed {
            any_installed = true;
        } else {
            all_installed = false;
        }
        let real_binary = resolve_real_binary(tool, home, path_env).ok();
        let path_state = if !shim_installed {
            PathResolutionState::NotInstalled
        } else {
            match first_on_path(tool.binary_name(), path_env) {
                Some(first)
                    if is_shim_candidate(
                        &first,
                        Some(&dir),
                        dir_canon.as_deref(),
                        self_exe_canon.as_deref(),
                    ) =>
                {
                    PathResolutionState::Shimmed
                }
                Some(first) => {
                    any_shadowed = true;
                    PathResolutionState::Shadowed(first)
                }
                None => {
                    any_shadowed = true;
                    PathResolutionState::Shadowed(dir.clone())
                }
            }
        };
        tools.push(ToolShimStatus {
            tool,
            shim_installed,
            path_state,
            real_binary,
            default: defaults.get(tool).cloned(),
        });
    }

    let master = if !any_installed {
        MasterShimState::NotInstalled
    } else if all_installed && !any_shadowed {
        MasterShimState::Active
    } else if all_installed && shell_path_configured(home) {
        MasterShimState::ShellConfigured
    } else {
        MasterShimState::NeedsPath
    };

    let path_diagnostic = match master {
        MasterShimState::NeedsPath => diagnose_needs_path(home, &tools),
        MasterShimState::ShellConfigured => Some(
            "Shell PATH is configured. This app inherited a different PATH. Reload older terminal tabs; check routing there with 'trogdor shims status'.".into(),
        ),
        _ => None,
    };

    ShimSystemStatus {
        master,
        shims_dir: dir,
        path_snippet: path_export_snippet(),
        reload_snippet: shell_reload_snippet_for_home(home),
        defaults,
        defaults_error,
        path_diagnostic,
        tools,
    }
}

/// Inspect files and the current process PATH without starting a shell. GUI launches may
/// inherit a different PATH than terminal tabs; shell profiles are never evaluated here.
pub fn inspect_status_live_with_path(
    data_dir: &Path,
    home: &Path,
) -> (ShimSystemStatus, Option<OsString>) {
    let inherited = std::env::var_os("PATH");
    let status = inspect_status(data_dir, home, inherited.as_deref());
    (status, inherited)
}

/// Inspect shim status in the current process without launching subprocesses.
pub fn inspect_status_live(data_dir: &Path, home: &Path) -> ShimSystemStatus {
    inspect_status_live_with_path(data_dir, home).0
}

/// Drain-then-Flip state machine (`INV-SHIM` — strictly in-memory, 2 consecutive idle ticks + 10s hysteresis).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrainState {
    WaitingForWork {
        active_sessions: usize,
        burning: bool,
    },
    CoolingDown {
        idle_ticks: u8,
        idle_since_ms: i64,
    },
}

#[derive(Debug, Clone)]
pub struct PendingDrain {
    pub tool: ShimTool,
    pub target: ToolDefault,
    pub queued_at_ms: i64,
    pub baseline_tool_set_at_ms: Option<i64>,
    pub last_observed_at_ms: i64,
    pub state: DrainState,
}

#[derive(Debug, Clone, Copy)]
pub struct ProviderActivity {
    pub observed_at_ms: i64,
    pub snapshot_fresh: bool,
    pub active_sessions: usize,
    pub burn_velocity: f64,
    pub target_still_present_and_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrainStep {
    Pending,
    ReadyToFlip,
    Cancel { reason: String },
}

impl PendingDrain {
    pub fn new(
        tool: ShimTool,
        target: ToolDefault,
        baseline_tool_set_at_ms: Option<i64>,
        now_ms: i64,
        active_sessions: usize,
        burning: bool,
    ) -> Self {
        Self {
            tool,
            target,
            queued_at_ms: now_ms,
            baseline_tool_set_at_ms,
            last_observed_at_ms: 0,
            state: DrainState::WaitingForWork {
                active_sessions,
                burning,
            },
        }
    }

    pub fn evaluate(&mut self, activity: ProviderActivity, now_ms: i64) -> DrainStep {
        if !activity.target_still_present_and_enabled {
            return DrainStep::Cancel {
                reason: format!(
                    "Queued {} switch cancelled because {} is no longer available.",
                    self.tool.binary_name(),
                    self.target.label
                ),
            };
        }
        if !activity.snapshot_fresh || activity.observed_at_ms > now_ms.saturating_add(5_000) {
            return DrainStep::Pending;
        }
        // Handle backward wall-clock jump cleanly instead of wedging forever.
        if now_ms < self.last_observed_at_ms.saturating_sub(5_000) {
            self.last_observed_at_ms = 0;
            if let DrainState::CoolingDown { .. } = self.state {
                self.state = DrainState::CoolingDown {
                    idle_ticks: 1,
                    idle_since_ms: now_ms,
                };
            }
        }
        if activity.observed_at_ms <= self.last_observed_at_ms {
            return DrainStep::Pending;
        }
        self.last_observed_at_ms = activity.observed_at_ms;

        // Fail closed on NaN/Inf velocity: treat non-finite burn as busy.
        let burning = !activity.burn_velocity.is_finite() || activity.burn_velocity > 0.0;
        if activity.active_sessions > 0 || burning {
            self.state = DrainState::WaitingForWork {
                active_sessions: activity.active_sessions,
                burning,
            };
            return DrainStep::Pending;
        }

        match self.state {
            DrainState::WaitingForWork { .. } => {
                self.state = DrainState::CoolingDown {
                    idle_ticks: 1,
                    idle_since_ms: now_ms,
                };
                DrainStep::Pending
            }
            DrainState::CoolingDown {
                idle_ticks,
                idle_since_ms,
            } => {
                if now_ms < idle_since_ms {
                    self.state = DrainState::CoolingDown {
                        idle_ticks: 1,
                        idle_since_ms: now_ms,
                    };
                    return DrainStep::Pending;
                }
                let next_ticks = idle_ticks.saturating_add(1);
                let elapsed = now_ms.saturating_sub(idle_since_ms);
                self.state = DrainState::CoolingDown {
                    idle_ticks: next_ticks,
                    idle_since_ms,
                };
                if next_ticks >= REQUIRED_IDLE_TICKS && elapsed >= MIN_IDLE_COOLDOWN_MS {
                    DrainStep::ReadyToFlip
                } else {
                    DrainStep::Pending
                }
            }
        }
    }
}

#[cfg(test)]
mod session_and_launch_recovery_tests {
    use super::*;

    #[test]
    fn extract_resumed_session_id_parses_all_tools_and_rejects_traversal() {
        let os = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            extract_resumed_session_id(
                ShimTool::Antigravity,
                &os(&["--conversation", "40415a37-da10-48fb-87dc-783b660f4c82"])
            )
            .as_deref(),
            Some("40415a37-da10-48fb-87dc-783b660f4c82")
        );
        assert_eq!(
            extract_resumed_session_id(
                ShimTool::Antigravity,
                &os(&["--resume=abc-123", "-p", "hi"])
            )
            .as_deref(),
            Some("abc-123")
        );
        assert_eq!(
            extract_resumed_session_id(ShimTool::Claude, &os(&["-r", "sess_01"])).as_deref(),
            Some("sess_01")
        );
        assert_eq!(
            extract_resumed_session_id(ShimTool::Codex, &os(&["resume", "--json", "codex-99"]))
                .as_deref(),
            Some("codex-99")
        );
        // Hostile traversal / flag injection / after `--` must be ignored.
        assert_eq!(
            extract_resumed_session_id(
                ShimTool::Antigravity,
                &os(&["--conversation", "../secret"])
            ),
            None
        );
        assert_eq!(
            extract_resumed_session_id(ShimTool::Antigravity, &os(&["--conversation", "-evil"])),
            None
        );
        assert_eq!(
            extract_resumed_session_id(
                ShimTool::Antigravity,
                &os(&["--", "--conversation", "40415a37"])
            ),
            None
        );
    }

    #[test]
    fn cross_account_resume_mismatch_blocks_only_when_session_owned_by_other_local_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data = tmp.path().join("data");
        let native_cfg = home.join(".gemini/antigravity-cli");
        let dest_home = home.join(".crew-homes/antigravity-drestablet");
        let dest_cfg = dest_home.join(".gemini/antigravity-cli");
        fs::create_dir_all(native_cfg.join("conversations")).unwrap();
        fs::create_dir_all(dest_cfg.join("conversations")).unwrap();
        fs::create_dir_all(&data).unwrap();

        // Session lives in native account, NOT in destination account.
        let sid = "40415a37-da10-48fb-87dc-783b660f4c82";
        fs::write(
            native_cfg.join("conversations").join(format!("{sid}.db")),
            b"db",
        )
        .unwrap();

        let target = ToolDefault {
            account_key: "crew:antigravity:antigravity-drestablet".into(),
            label: "AntiGravity-DresTablet".into(),
            env_home: dest_home.clone(),
            config_root: dest_cfg.clone(),
            set_at_ms: 1_000,
        };
        set_maestro_agent_route(
            &data,
            &home,
            "agent-1",
            ShimTool::Antigravity,
            target,
            true,
            1_000,
        )
        .unwrap();

        let real_bin = tmp.path().join("agy");
        let args = vec![
            OsString::from("--dangerously-skip-permissions"),
            OsString::from("--output-format"),
            OsString::from("stream-json"),
            OsString::from("--conversation"),
            OsString::from(sid),
            OsString::from("-p"),
            OsString::from("hi"),
        ];
        // 1. Inside Maestro with inline `-p`, Antigravity seamlessly rolls over instead of failing with code 2!
        let (cmd, _warn, attr) = build_shim_command_with_attribution(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &args,
            0,
            &|k| match k {
                "MAESTRO_CALLER_AGENT_ID" => Some(OsString::from("agent-1")),
                _ => None,
            },
        );
        assert!(
            attr.blocked_error.is_none(),
            "Maestro headless Antigravity turn must seamlessly roll over instead of blocking"
        );
        let effective_args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            !effective_args.iter().any(|a| a == "--conversation"),
            "old --conversation flag must be stripped: {effective_args:?}"
        );
        assert_eq!(effective_args[0], "--dangerously-skip-permissions");
        assert_eq!(effective_args[1], "--output-format");
        assert_eq!(effective_args[2], "stream-json");
        assert_eq!(effective_args[3], "-p");
        assert!(effective_args[4].contains("Trogdor automatic account rollover"));
        assert!(effective_args[4].contains(sid));
        assert!(effective_args[4].contains("AntiGravity-DresTablet"));
        assert!(effective_args[4].ends_with("hi"));

        // 2. Interactive (no `-p` prompt) or stream-json stdin inside Maestro still blocks cleanly with concise message.
        let interactive_args = vec![OsString::from("--conversation"), OsString::from(sid)];
        let (_cmd_int, _warn_int, attr_int) = build_shim_command_with_attribution(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &interactive_args,
            0,
            &|k| match k {
                "MAESTRO_CALLER_AGENT_ID" => Some(OsString::from("agent-1")),
                _ => None,
            },
        );
        let err = attr_int
            .blocked_error
            .expect("interactive cross-account resume must be blocked with recovery message");
        assert!(err.contains(sid));
        assert!(err.contains("Context -> Compact"));
        assert!(
            err.len() <= 200,
            "Maestro error must stay concise to avoid toast truncation: len={} ({err})",
            err.len()
        );

        let stream_in_args = vec![
            OsString::from("--input-format"),
            OsString::from("stream-json"),
            OsString::from("--conversation"),
            OsString::from(sid),
            OsString::from("-p"),
            OsString::from("hi"),
        ];
        let (_cmd_s, _warn_s, attr_s) = build_shim_command_with_attribution(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &stream_in_args,
            0,
            &|k| match k {
                "MAESTRO_CALLER_AGENT_ID" => Some(OsString::from("agent-1")),
                _ => None,
            },
        );
        assert!(
            attr_s.blocked_error.is_some(),
            "stream-json stdin turns must not rewrite -p args"
        );

        // 3. Unknown/remote session (present nowhere locally) must NOT false-positive block or strip.
        let remote_args = vec![
            OsString::from("--conversation"),
            OsString::from("remote-only-conv-123"),
            OsString::from("-p"),
            OsString::from("hi"),
        ];
        let (cmd2, _warn2, attr2) = build_shim_command_with_attribution(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &remote_args,
            0,
            &|k| match k {
                "MAESTRO_CALLER_AGENT_ID" => Some(OsString::from("agent-1")),
                _ => None,
            },
        );
        assert!(attr2.blocked_error.is_none());
        let remote_out: Vec<String> = cmd2
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            remote_out,
            vec!["--conversation", "remote-only-conv-123", "-p", "hi"]
        );

        // 4. Once the session exists in destination profile, resuming passes through untouched.
        fs::write(
            dest_cfg.join("conversations").join(format!("{sid}.db")),
            b"db",
        )
        .unwrap();
        let (cmd3, _warn3, attr3) = build_shim_command_with_attribution(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &args,
            0,
            &|k| match k {
                "MAESTRO_CALLER_AGENT_ID" => Some(OsString::from("agent-1")),
                _ => None,
            },
        );
        assert!(attr3.blocked_error.is_none());
        let same_out: Vec<String> = cmd3
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(same_out.iter().any(|a| a == "--conversation"));
        assert_eq!(same_out.last().map(String::as_str), Some("hi"));
    }

    #[test]
    fn seamless_rollover_harvests_redacted_context_handles_flat_private_profiles_and_codex_claude_boundaries()
     {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data = tmp.path().join("data");
        // Flat private profile layout: data/profiles/tokenburner000 (actual runtime layout!)
        let priv_home = data.join("profiles/tokenburner000");
        let priv_cfg = priv_home.join(".gemini/antigravity-cli");
        let crew_home = home.join(".crew-homes/antigravity-drestablet");
        let crew_cfg = crew_home.join(".gemini/antigravity-cli");
        fs::create_dir_all(priv_cfg.join("conversations")).unwrap();
        fs::create_dir_all(crew_cfg.join("conversations")).unwrap();

        let sid = "b11628f1-ba2a-478b-ba1e-8a5d992e4b03";
        fs::write(
            crew_cfg.join("conversations").join(format!("{sid}.db")),
            b"db",
        )
        .unwrap();
        let logs_dir = crew_cfg
            .join("brain")
            .join(sid)
            .join(".system_generated/logs");
        fs::create_dir_all(&logs_dir).unwrap();
        fs::write(
            logs_dir.join("transcript.jsonl"),
            concat!(
                "{\"type\":\"USER_INPUT\",\"content\":\"Release v1.2.3 using secret sk-ant-api03-SUPERSECRET1234567890abcdef\"}\n",
                "{\"type\":\"PLANNER_RESPONSE\",\"response\":\"Prepared the v1.2.3 release checklist and verified all tests.\"}\n"
            ),
        )
        .unwrap();

        // Route agent to flat private profile `tokenburner000`.
        let target_tb = ToolDefault {
            account_key: "private:antigravity:tokenburner000".into(),
            label: "tokenburner000".into(),
            env_home: priv_home.clone(),
            config_root: priv_cfg.clone(),
            set_at_ms: 2_000,
        };
        set_maestro_agent_route(
            &data,
            &home,
            "flashmob-agent",
            ShimTool::Antigravity,
            target_tb,
            true,
            2_000,
        )
        .unwrap();

        let real_bin = tmp.path().join("agy");
        let args = vec![
            OsString::from("--output-format"),
            OsString::from("stream-json"),
            OsString::from("--conversation"),
            OsString::from(sid),
            OsString::from("-p"),
            OsString::from("- proceed with publish"),
        ];
        let (cmd, _warn, attr) = build_shim_command_with_attribution(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &args,
            0,
            &|k| match k {
                "MAESTRO_CALLER_AGENT_ID" => Some(OsString::from("flashmob-agent")),
                _ => None,
            },
        );
        assert!(attr.blocked_error.is_none());
        assert!(matches!(attr.exec_mode, ShimExecMode::AliasedProxy(_)));
        let out_args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(out_args.len(), 4);
        assert_eq!(out_args[0], "--output-format");
        assert_eq!(out_args[1], "stream-json");
        assert_eq!(out_args[2], "-p");
        assert!(
            out_args[3].contains("Prepared the v1.2.3 release checklist"),
            "harvested prior turn must be carried over: {}",
            out_args[3]
        );
        assert!(
            !out_args[3].contains("SUPERSECRET1234567890abcdef"),
            "secrets from prior transcript MUST be redacted: {}",
            out_args[3]
        );
        assert!(out_args[3].ends_with("- proceed with publish"));

        // Reverse direction: session created in flat `data/profiles/tokenburner000` is found
        // when switching back to `drestablet`!
        let sid2 = "2694f808-5c53-44f5-8bc2-8c8fee91e475";
        fs::write(
            priv_cfg.join("conversations").join(format!("{sid2}.db")),
            b"db",
        )
        .unwrap();
        let target_crew = ToolDefault {
            account_key: "crew:antigravity:antigravity-drestablet".into(),
            label: "AntiGravity-DresTablet".into(),
            env_home: crew_home.clone(),
            config_root: crew_cfg.clone(),
            set_at_ms: 3_000,
        };
        set_maestro_agent_route(
            &data,
            &home,
            "flashmob-agent",
            ShimTool::Antigravity,
            target_crew,
            true,
            3_000,
        )
        .unwrap();
        let rev_args = vec![
            OsString::from("--output-format=stream-json"),
            OsString::from("--conversation"),
            OsString::from(sid2),
            OsString::from("-p"),
            OsString::from("continue"),
        ];
        let (rev_cmd, _, rev_attr) = build_shim_command_with_attribution(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &rev_args,
            0,
            &|k| match k {
                "MAESTRO_CALLER_AGENT_ID" => Some(OsString::from("flashmob-agent")),
                _ => None,
            },
        );
        assert!(rev_attr.blocked_error.is_none());
        let rev_out: Vec<String> = rev_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!rev_out.iter().any(|a| a == "--conversation"));
        assert!(rev_out[2].contains(sid2));

        // Non-Maestro CLI invocation with `-p` must still fail closed (never silently strip).
        set_default(
            &data,
            &home,
            ShimTool::Antigravity,
            ToolDefault {
                account_key: "crew:antigravity:antigravity-drestablet".into(),
                label: "AntiGravity-DresTablet".into(),
                env_home: crew_home.clone(),
                config_root: crew_cfg.clone(),
                set_at_ms: 4_000,
            },
            None,
            4_000,
        )
        .unwrap();
        let (_cli_cmd, _, cli_attr) = build_shim_command_with_attribution(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &rev_args,
            0,
            &|_| None,
        );
        assert!(
            cli_attr
                .blocked_error
                .as_deref()
                .is_some_and(|e| e.contains("TROGDOR_BYPASS_SHIM=1")),
            "non-Maestro CLI resume mismatch must stay fail-closed"
        );

        // Huge prompt (>192 KiB) must stay bounded and never inject a huge transcript.
        let huge_prompt = "x".repeat(200 * 1024);
        let huge_args = vec![
            OsString::from("--output-format"),
            OsString::from("stream-json"),
            OsString::from("--conversation"),
            OsString::from(sid),
            OsString::from("-p"),
            OsString::from(&huge_prompt),
        ];
        let target_tb2 = ToolDefault {
            account_key: "private:antigravity:tokenburner000".into(),
            label: "tokenburner000".into(),
            env_home: priv_home.clone(),
            config_root: priv_cfg.clone(),
            set_at_ms: 5_000,
        };
        set_maestro_agent_route(
            &data,
            &home,
            "flashmob-agent",
            ShimTool::Antigravity,
            target_tb2,
            true,
            5_000,
        )
        .unwrap();
        let (huge_cmd, _, huge_attr) = build_shim_command_with_attribution(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &huge_args,
            0,
            &|k| match k {
                "MAESTRO_CALLER_AGENT_ID" => Some(OsString::from("flashmob-agent")),
                _ => None,
            },
        );
        assert!(huge_attr.blocked_error.is_none());
        let huge_out: Vec<String> = huge_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            huge_out[3].len() < huge_prompt.len() + 512,
            "huge prompt must only get concise rollover header"
        );

        // Codex exec --json resume <id> <prompt> rolls over; non-stream-json Claude stays fail-closed,
        // while headless stream-json Claude rolls over cleanly in both Option 1 and Option 2.
        let codex_a = home.join(".codex");
        let codex_b = data.join("profiles/codex-alt");
        fs::create_dir_all(codex_a.join("sessions/2026/12/05")).unwrap();
        fs::create_dir_all(codex_b.join("sessions")).unwrap();
        let codex_sid = "019ab123-4567-7890-abcd-ef0123456789";
        fs::write(
            codex_a
                .join("sessions/2026/12/05")
                .join(format!("rollout-2026-12-05-{codex_sid}.jsonl")),
            "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"audit shim\"}]}}\n",
        )
        .unwrap();
        set_maestro_agent_route(
            &data,
            &home,
            "codex-agent",
            ShimTool::Codex,
            ToolDefault {
                account_key: "private:codex:codex-alt".into(),
                label: "Codex Alt".into(),
                env_home: codex_b.clone(),
                config_root: codex_b.clone(),
                set_at_ms: 6_000,
            },
            true,
            6_000,
        )
        .unwrap();
        let codex_args = vec![
            OsString::from("exec"),
            OsString::from("--json"),
            OsString::from("resume"),
            OsString::from(codex_sid),
            OsString::from("ship the fix"),
        ];
        let (codex_cmd, _, codex_attr) = build_shim_command_with_attribution(
            ShimTool::Codex,
            &data,
            &home,
            &tmp.path().join("codex"),
            &codex_args,
            0,
            &|k| match k {
                "MAESTRO_CALLER_AGENT_ID" => Some(OsString::from("codex-agent")),
                _ => None,
            },
        );
        assert!(codex_attr.blocked_error.is_none());
        let codex_out: Vec<String> = codex_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(codex_out.len(), 3);
        assert_eq!(codex_out[0], "exec");
        assert_eq!(codex_out[1], "--json");
        assert!(codex_out[2].contains("Trogdor automatic account rollover"));
        assert!(codex_out[2].ends_with("ship the fix"));

        // Claude without `--output-format stream-json` must stay fail-closed with concise message.
        let claude_a = home.join(".claude");
        let claude_b = data.join("profiles/claude-alt");
        fs::create_dir_all(claude_a.join("sessions")).unwrap();
        fs::create_dir_all(claude_b.join("sessions")).unwrap();
        let claude_sid = "claude-sess-001";
        fs::write(
            claude_a.join("sessions").join(format!("{claude_sid}.json")),
            b"{}",
        )
        .unwrap();
        set_maestro_agent_route(
            &data,
            &home,
            "claude-agent",
            ShimTool::Claude,
            ToolDefault {
                account_key: "private:claude:claude-alt".into(),
                label: "Claude Alt".into(),
                env_home: claude_b.clone(),
                config_root: claude_b.clone(),
                set_at_ms: 7_000,
            },
            true,
            7_000,
        )
        .unwrap();
        let claude_args = vec![
            OsString::from("--resume"),
            OsString::from(claude_sid),
            OsString::from("-p"),
            OsString::from("hi"),
        ];
        let (_cl_cmd, _, cl_attr) = build_shim_command_with_attribution(
            ShimTool::Claude,
            &data,
            &home,
            &tmp.path().join("claude"),
            &claude_args,
            0,
            &|k| match k {
                "MAESTRO_CALLER_AGENT_ID" => Some(OsString::from("claude-agent")),
                _ => None,
            },
        );
        let cl_err = cl_attr
            .blocked_error
            .expect("Claude non-stream-json Maestro resume mismatch must remain fail-closed");
        assert!(cl_err.len() <= 200);

        // Headless Claude WITH `--output-format stream-json` (and without `--input-format stream-json`)
        // rolls over cleanly in both Option 1 and Option 2.
        let claude_headless_args = vec![
            OsString::from("--output-format"),
            OsString::from("stream-json"),
            OsString::from("--resume"),
            OsString::from(claude_sid),
            OsString::from("-p"),
            OsString::from("continue claude"),
        ];
        let (cl_h_cmd, _, cl_h_attr) = build_shim_command_with_attribution(
            ShimTool::Claude,
            &data,
            &home,
            &tmp.path().join("claude"),
            &claude_headless_args,
            0,
            &|k| match k {
                "MAESTRO_CALLER_AGENT_ID" => Some(OsString::from("claude-agent")),
                "MAESTRO_SESSION_ROLLOVER" => Some(OsString::from("1")),
                _ => None,
            },
        );
        assert!(cl_h_attr.blocked_error.is_none());
        assert!(matches!(
            cl_h_attr.exec_mode,
            ShimExecMode::NativeRollover(_)
        ));
        let cl_h_out: Vec<String> = cl_h_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!cl_h_out.iter().any(|a| a == "--resume"));
        assert!(cl_h_out.last().unwrap().ends_with("continue claude"));

        // Nested pinned shim invocation must suppress turn record overwrite so parent PID/account stay intact.
        let (_nested_cmd, _, nested_attr) = build_shim_command_with_attribution(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &[OsString::from("--version")],
            1,
            &|k| match k {
                "MAESTRO_CALLER_AGENT_ID" => Some(OsString::from("flashmob-agent")),
                "TROGDOR_SHIM_PINNED_TOOL" => Some(OsString::from("antigravity")),
                _ => None,
            },
        );
        assert!(
            nested_attr.suppress_turn_record,
            "nested shim child must not clobber parent maestro-turns record"
        );
    }

    #[test]
    fn ensure_and_validate_launch_target_recreates_missing_canonical_claude_dir_and_rejects_escapes()
     {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data = tmp.path().join("data");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&data).unwrap();

        let missing_fyc = home.join(".claude-fyc");
        let target = ToolDefault {
            account_key: "crew:claude:claude-fyc".into(),
            label: "Claude Code - fyc".into(),
            env_home: missing_fyc.clone(),
            config_root: missing_fyc.clone(),
            set_at_ms: 1_000,
        };
        // Routing/default validation still fails closed when the folder is absent.
        assert!(validate_tool_default(&data, &home, ShimTool::Claude, &target).is_err());

        // Explicit Launch CLI recovery creates the canonical 0700 folder and validates it.
        let (env_canon, cfg_canon) =
            ensure_and_validate_launch_target(&data, &home, ShimTool::Claude, &target).unwrap();
        assert_eq!(env_canon, missing_fyc.canonicalize().unwrap());
        assert_eq!(cfg_canon, env_canon);
        assert!(missing_fyc.is_dir());

        // Hostile paths (traversal, outside allowed prefix) remain strictly rejected.
        let hostile_escape = ToolDefault {
            account_key: "crew:claude:evil".into(),
            label: "Evil".into(),
            env_home: home.join(".claude-fyc/../pwned"),
            config_root: home.join(".claude-fyc/../pwned"),
            set_at_ms: 1_000,
        };
        assert!(
            ensure_and_validate_launch_target(&data, &home, ShimTool::Claude, &hostile_escape)
                .is_err()
        );
        assert!(!home.join("pwned").exists());

        let hostile_outside = ToolDefault {
            account_key: "crew:claude:outside".into(),
            label: "Outside".into(),
            env_home: tmp.path().join("not-in-home"),
            config_root: tmp.path().join("not-in-home"),
            set_at_ms: 1_000,
        };
        assert!(
            ensure_and_validate_launch_target(&data, &home, ShimTool::Claude, &hostile_outside)
                .is_err()
        );
        assert!(!tmp.path().join("not-in-home").exists());
    }

    #[test]
    fn shim_strips_dead_ephemeral_proxy_certs_and_loopback_proxies_but_preserves_live_and_corp() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data = tmp.path().join("data");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&data).unwrap();
        let real_bin = tmp.path().join("agy");

        let dead_cert = tmp.path().join("proxy_cert_dead_49630.pem");
        let live_cert = tmp.path().join("proxy_cert_live_49631.pem");
        let corp_cert = tmp.path().join("corp_root_ca.pem");
        fs::write(&live_cert, b"-----BEGIN CERTIFICATE-----\n").unwrap();
        fs::write(&corp_cert, b"-----BEGIN CERTIFICATE-----\n").unwrap();

        let removed_keys = |cmd: &Command| -> std::collections::BTreeSet<String> {
            cmd.get_envs()
                .filter(|(_, v)| v.is_none())
                .map(|(k, _)| k.to_string_lossy().into_owned())
                .collect()
        };

        // 1. Dead ephemeral proxy_cert_*.pem + loopback proxy vars are stripped,
        // while a non-loopback corporate proxy and a live corporate CA var are preserved.
        let (cmd_dead, warn_dead) = build_shim_command_with_env(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &[],
            0,
            |k| match k {
                "SSL_CERT_FILE" | "NODE_EXTRA_CA_CERTS" | "npm_config_cafile" => {
                    Some(dead_cert.as_os_str().to_os_string())
                }
                "CURL_CA_BUNDLE" => Some(corp_cert.as_os_str().to_os_string()),
                "HTTP_PROXY" => Some(OsString::from("http://127.0.0.1:49630")),
                "https_proxy" => Some(OsString::from("http://localhost:49630")),
                "ALL_PROXY" => Some(OsString::from("socks5://[::1]:49630")),
                "http_proxy" => Some(OsString::from("127.0.0.1:49630")),
                "HTTPS_PROXY" => Some(OsString::from("http://proxy.corp.example:8080")),
                "all_proxy" => Some(OsString::from("http://127.0.0.1.evil.example:8080")),
                "GRPC_PROXY_EXP" => Some(OsString::from("http://localhost.corp.example:8080")),
                _ => None,
            },
        );
        assert!(warn_dead.is_none());
        let removed = removed_keys(&cmd_dead);
        for key in [
            "SSL_CERT_FILE",
            "NODE_EXTRA_CA_CERTS",
            "npm_config_cafile",
            "HTTP_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "http_proxy",
        ] {
            assert!(
                removed.contains(key),
                "dead ephemeral cert + loopback proxy var {key} must be stripped: {removed:?}"
            );
        }
        for preserved in [
            "CURL_CA_BUNDLE",
            "HTTPS_PROXY",
            "all_proxy",
            "GRPC_PROXY_EXP",
        ] {
            assert!(
                !removed.contains(preserved),
                "live corp CA / non-loopback proxy var {preserved} must be preserved: {removed:?}"
            );
        }

        // 2. Live proxy_cert_*.pem + loopback proxy must NOT be stripped (active sandbox proxy).
        let (cmd_live, _) = build_shim_command_with_env(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &[],
            0,
            |k| match k {
                "SSL_CERT_FILE" | "NODE_EXTRA_CA_CERTS" => {
                    Some(live_cert.as_os_str().to_os_string())
                }
                "HTTP_PROXY" | "HTTPS_PROXY" => Some(OsString::from("http://127.0.0.1:49631")),
                _ => None,
            },
        );
        let removed_live = removed_keys(&cmd_live);
        for key in [
            "SSL_CERT_FILE",
            "NODE_EXTRA_CA_CERTS",
            "HTTP_PROXY",
            "HTTPS_PROXY",
        ] {
            assert!(
                !removed_live.contains(key),
                "live proxy cert / proxy var {key} must not be stripped: {removed_live:?}"
            );
        }

        // 3. Legitimate loopback proxy with no dead ephemeral proxy_cert_*.pem must be untouched.
        let (cmd_local_proxy, _) = build_shim_command_with_env(
            ShimTool::Antigravity,
            &data,
            &home,
            &real_bin,
            &[],
            0,
            |k| match k {
                "SSL_CERT_FILE" => Some(corp_cert.as_os_str().to_os_string()),
                "HTTP_PROXY" | "HTTPS_PROXY" => Some(OsString::from("http://127.0.0.1:8888")),
                _ => None,
            },
        );
        let removed_local = removed_keys(&cmd_local_proxy);
        assert!(
            !removed_local.contains("HTTP_PROXY") && !removed_local.contains("HTTPS_PROXY"),
            "legitimate local proxy without dead ephemeral cert must be preserved"
        );

        // 4. Direct unit check on hostile lookalike loopback URLs.
        for loopback in [
            "http://127.0.0.1:49630",
            "https://localhost:8080",
            "http://LOCALHOST:8080",
            "http://[::1]:49630",
            "127.0.0.1:49630",
            "localhost:49630",
            "[::1]:49630",
            "http://user:pass@127.0.0.1:49630",
        ] {
            assert!(
                is_loopback_proxy_url(OsStr::new(loopback)),
                "{loopback} must be recognized as loopback"
            );
        }
        for non_loopback in [
            "http://127.0.0.1.evil.com:8080",
            "http://localhost.corp.com:8080",
            "http://127.0.0.1@proxy.corp.com:8080",
            "http://proxy.corp.com:3128",
            "http://10.0.0.1:8080",
            "",
            "   ",
        ] {
            assert!(
                !is_loopback_proxy_url(OsStr::new(non_loopback)),
                "{non_loopback} must NOT be classified as loopback"
            );
        }
    }

    #[test]
    fn isolated_home_inherits_host_docker_and_toolchain_env_respects_overrides_and_guards_symlinks_and_sun_path()
     {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let real_home = root.join("h");
        fs::create_dir_all(real_home.join(".docker/run")).unwrap();
        fs::create_dir_all(real_home.join(".rustup")).unwrap();
        fs::create_dir_all(real_home.join(".cargo")).unwrap();
        fs::write(real_home.join(".gitconfig"), b"[user]\n\tname = Test\n").unwrap();

        let env_map = |cmd: &Command| -> std::collections::BTreeMap<String, Option<String>> {
            cmd.get_envs()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.map(|s| s.to_string_lossy().into_owned()),
                    )
                })
                .collect()
        };

        // 1. Real-home Docker, Git, Rustup, and Cargo env vars are inherited when unset.
        let mut cmd = Command::new("agy");
        inherit_host_toolchain_env(&mut cmd, &real_home, &|_| None);
        let envs = env_map(&cmd);
        assert_eq!(
            envs.get("DOCKER_CONFIG").and_then(|v| v.as_deref()),
            Some(real_home.join(".docker").to_string_lossy().as_ref())
        );
        assert_eq!(
            envs.get("RUSTUP_HOME").and_then(|v| v.as_deref()),
            Some(real_home.join(".rustup").to_string_lossy().as_ref())
        );
        assert_eq!(
            envs.get("CARGO_HOME").and_then(|v| v.as_deref()),
            Some(real_home.join(".cargo").to_string_lossy().as_ref())
        );
        assert_eq!(
            envs.get("GIT_CONFIG_GLOBAL").and_then(|v| v.as_deref()),
            Some(real_home.join(".gitconfig").to_string_lossy().as_ref())
        );
        #[cfg(unix)]
        {
            let dh = envs
                .get("DOCKER_HOST")
                .and_then(|v| v.as_deref())
                .expect("DOCKER_HOST must be set for isolated HOME");
            let sock = dh.strip_prefix("unix://").expect("unix:// scheme");
            assert!(
                sock.len() <= MAX_UNIX_SOCKET_PATH_BYTES,
                "DOCKER_HOST socket path must fit macOS sun_path limit (<=103): len={} ({sock})",
                sock.len()
            );
        }

        // 2. Explicit caller-provided overrides must NEVER be overwritten.
        let mut cmd_override = Command::new("agy");
        inherit_host_toolchain_env(&mut cmd_override, &real_home, &|k| match k {
            "DOCKER_HOST" => Some(OsString::from("unix:///custom/docker.sock")),
            "DOCKER_CONFIG" => Some(OsString::from("/custom/docker")),
            "RUSTUP_HOME" => Some(OsString::from("/custom/rustup")),
            "CARGO_HOME" => Some(OsString::from("/custom/cargo")),
            "GIT_CONFIG_GLOBAL" => Some(OsString::from("/custom/gitconfig")),
            _ => None,
        });
        let ov_envs = env_map(&cmd_override);
        for key in [
            "DOCKER_HOST",
            "DOCKER_CONFIG",
            "RUSTUP_HOME",
            "CARGO_HOME",
            "GIT_CONFIG_GLOBAL",
        ] {
            assert!(
                !ov_envs.contains_key(key),
                "explicit caller {key} must not be overwritten"
            );
        }

        // 3. Hostile symlinked `.docker` / `.rustup` / `.cargo` must be rejected fail-closed.
        #[cfg(unix)]
        {
            let sym_home = root.join("sym-h");
            let outside_dir = root.join("outside-docker");
            fs::create_dir_all(&sym_home).unwrap();
            fs::create_dir_all(outside_dir.join("run")).unwrap();
            std::os::unix::fs::symlink(&outside_dir, sym_home.join(".docker")).unwrap();
            std::os::unix::fs::symlink(&outside_dir, sym_home.join(".rustup")).unwrap();
            std::os::unix::fs::symlink(&outside_dir, sym_home.join(".cargo")).unwrap();

            let mut cmd_sym = Command::new("agy");
            inherit_host_toolchain_env(&mut cmd_sym, &sym_home, &|_| None);
            let sym_envs = env_map(&cmd_sym);
            assert!(!sym_envs.contains_key("DOCKER_CONFIG"));
            assert!(!sym_envs.contains_key("RUSTUP_HOME"));
            assert!(!sym_envs.contains_key("CARGO_HOME"));
            if let Some(Some(dh)) = sym_envs.get("DOCKER_HOST") {
                assert!(
                    !dh.contains("sym-h") && !dh.contains("outside-docker"),
                    "symlinked .docker must never produce DOCKER_HOST: {dh}"
                );
            }

            // 4. Overlong user home (>103 bytes for `.docker/run/docker.sock`) must NEVER emit an overlong DOCKER_HOST.
            let long_home = root
                .join("very-long-directory-segment-exceeding-unix-socket-limit")
                .join("nested-application-support-profiles-tokenburner000");
            fs::create_dir_all(long_home.join(".docker/run")).unwrap();
            assert!(
                long_home
                    .join(".docker/run/docker.sock")
                    .as_os_str()
                    .as_encoded_bytes()
                    .len()
                    > MAX_UNIX_SOCKET_PATH_BYTES
            );
            let mut cmd_long = Command::new("agy");
            inherit_host_toolchain_env(&mut cmd_long, &long_home, &|_| None);
            let long_envs = env_map(&cmd_long);
            if let Some(Some(dh)) = long_envs.get("DOCKER_HOST") {
                let sock = dh.strip_prefix("unix://").unwrap();
                assert!(
                    sock.len() <= MAX_UNIX_SOCKET_PATH_BYTES,
                    "overlong DOCKER_HOST must never be emitted: len={} ({sock})",
                    sock.len()
                );
                assert_eq!(sock, "/var/run/docker.sock");
            }
        }
    }

    #[test]
    fn alias_store_rejects_symlinks_unsafe_ids_and_enforces_lru_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let data = root.join("data");
        let cfg = data.join("profiles/acct-b/.gemini/antigravity-cli");
        fs::create_dir_all(&cfg).unwrap();

        // 1. Unsafe session IDs are rejected fail-closed.
        for bad in ["../escape", "-flag", ".hidden", "bad/id", "with space", ""] {
            assert!(
                upsert_maestro_session_alias(
                    &data,
                    MaestroSessionAlias {
                        tool: ShimTool::Antigravity,
                        virtual_session_id: bad.into(),
                        real_session_id: "good-real-1".into(),
                        account_key: "private:antigravity:b".into(),
                        config_root: cfg.clone(),
                        updated_at_ms: 100,
                    },
                )
                .is_err(),
                "must reject unsafe virtual_session_id {bad:?}"
            );
            assert!(
                upsert_maestro_session_alias(
                    &data,
                    MaestroSessionAlias {
                        tool: ShimTool::Antigravity,
                        virtual_session_id: "good-virt-1".into(),
                        real_session_id: bad.into(),
                        account_key: "private:antigravity:b".into(),
                        config_root: cfg.clone(),
                        updated_at_ms: 100,
                    },
                )
                .is_err(),
                "must reject unsafe real_session_id {bad:?}"
            );
        }

        // 2. LRU cap: write 514 aliases via locked atomic store; oldest 2 evicted, newest 512 kept.
        for i in 0..(MAX_MAESTRO_SESSION_ALIASES + 2) {
            upsert_maestro_session_alias(
                &data,
                MaestroSessionAlias {
                    tool: ShimTool::Antigravity,
                    virtual_session_id: format!("virt-{i:04}"),
                    real_session_id: format!("real-{i:04}"),
                    account_key: "private:antigravity:b".into(),
                    config_root: cfg.clone(),
                    updated_at_ms: 1_000 + i as i64,
                },
            )
            .unwrap();
        }
        let loaded = read_maestro_session_aliases(&data)
            .unwrap()
            .expect("aliases file exists");
        assert_eq!(loaded.aliases.len(), MAX_MAESTRO_SESSION_ALIASES);
        assert!(!loaded.aliases.contains_key(&maestro_session_alias_key(
            ShimTool::Antigravity,
            "virt-0000"
        )));
        assert!(!loaded.aliases.contains_key(&maestro_session_alias_key(
            ShimTool::Antigravity,
            "virt-0001"
        )));
        assert!(loaded.aliases.contains_key(&maestro_session_alias_key(
            ShimTool::Antigravity,
            "virt-0002"
        )));
        assert!(loaded.aliases.contains_key(&maestro_session_alias_key(
            ShimTool::Antigravity,
            &format!("virt-{:04}", MAX_MAESTRO_SESSION_ALIASES + 1)
        )));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(maestro_session_aliases_path(&data))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);

            // 3. Symlinked alias file is rejected fail-closed on both read and write.
            let sym_data = root.join("sym-data");
            fs::create_dir_all(&sym_data).unwrap();
            let outside = root.join("outside.json");
            fs::write(&outside, b"{}").unwrap();
            std::os::unix::fs::symlink(&outside, maestro_session_aliases_path(&sym_data)).unwrap();
            assert!(read_maestro_session_aliases(&sym_data).is_err());
            assert!(
                upsert_maestro_session_alias(
                    &sym_data,
                    MaestroSessionAlias {
                        tool: ShimTool::Claude,
                        virtual_session_id: "v1".into(),
                        real_session_id: "r1".into(),
                        account_key: "private:claude:b".into(),
                        config_root: cfg.clone(),
                        updated_at_ms: 5_000,
                    },
                )
                .is_err()
            );
        }
    }

    #[test]
    fn alias_stream_rewriter_is_strictly_field_scoped_handles_non_json_and_oversized_lines() {
        // 1. Antigravity: real `agy --output-format stream-json` emits `event: "init"` (no top-level ID),
        //    `event: "step_update"` (`step_update.conversation_id`), and `event: "result"` (`result.conversation_id`),
        //    plus top-level `conversation_id`/`session_id`. Non-`event=="result"`/`"step_update"` nested
        //    objects and text/content/message/input/output fields must NEVER be touched.
        let mut agy_rw = AliasStreamRewriter::new(ShimTool::Antigravity, "S_old".into(), None);
        let mut captured = Vec::new();
        let input = concat!(
            "plain non-json banner line with S_new\n",
            "{\"event\":\"init\",\"init\":{\"model\":\"gemini-2.5-pro\"}}\n",
            "{\"event\":\"step_update\",\"step_update\":{\"conversation_id\":\"S_new\",\"text\":\"Mentioning S_new in step\"}}\n",
            "{\"type\":\"assistant\",\"conversation_id\":\"S_new\",\"session_id\":\"S_new\",\"text\":\"Mentioning S_new in text\",\"content\":\"S_new\",\"message\":{\"text\":\"S_new\"},\"result\":{\"conversation_id\":\"S_new\"},\"step_update\":{\"conversation_id\":\"S_new\"},\"input\":\"S_new\",\"output\":\"S_new\"}\n",
            "  {\"event\":\"result\",\"result\":{\"conversation_id\":\"S_new\",\"output\":\"S_new\"}}\n",
            "{\"type\":\"bad_id\",\"conversation_id\":\"../evil\"}\n",
        );
        let mut out = Vec::new();
        let bp = stream_rewrite_aliased_stdout(input.as_bytes(), &mut out, &mut agy_rw, |id| {
            captured.push(id.to_string());
        });
        assert!(!bp, "normal EOF must return broken_pipe=false");
        assert_eq!(
            captured,
            vec!["S_new"],
            "must capture once on first valid ID (from event=step_update)"
        );
        let lines: Vec<&str> = std::str::from_utf8(&out).unwrap().lines().collect();
        assert_eq!(lines[0], "plain non-json banner line with S_new");
        let l1: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(l1["event"], "init");
        assert!(l1.get("conversation_id").is_none());
        let l2: serde_json::Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(l2["step_update"]["conversation_id"], "S_old");
        assert_eq!(l2["step_update"]["text"], "Mentioning S_new in step");
        let l3: serde_json::Value = serde_json::from_str(lines[3]).unwrap();
        assert_eq!(l3["conversation_id"], "S_old");
        assert_eq!(l3["session_id"], "S_old");
        assert_eq!(l3["text"], "Mentioning S_new in text");
        assert_eq!(l3["content"], "S_new");
        assert_eq!(l3["message"]["text"], "S_new");
        assert_eq!(
            l3["result"]["conversation_id"], "S_new",
            "nested result.conversation_id must NOT be rewritten when event != result"
        );
        assert_eq!(
            l3["step_update"]["conversation_id"], "S_new",
            "nested step_update.conversation_id must NOT be rewritten when event != step_update"
        );
        assert_eq!(l3["input"], "S_new");
        assert_eq!(l3["output"], "S_new");
        let l4: serde_json::Value = serde_json::from_str(lines[4]).unwrap();
        assert_eq!(
            l4["result"]["conversation_id"], "S_old",
            "leading ASCII whitespace before event=result must still rewrite result.conversation_id"
        );
        assert_eq!(l4["result"]["output"], "S_new");
        let l5: serde_json::Value = serde_json::from_str(lines[5]).unwrap();
        assert_eq!(l5["conversation_id"], "../evil");

        // 1b. EOF JSON line without trailing `\n` must be rewritten + captured with NO spurious `\n`.
        let mut eof_rw = AliasStreamRewriter::new(ShimTool::Antigravity, "S_old".into(), None);
        let mut eof_cap = Vec::new();
        let eof_in = "{\"event\":\"result\",\"result\":{\"conversation_id\":\"S_eof\"}}";
        let mut eof_out = Vec::new();
        let eof_bp =
            stream_rewrite_aliased_stdout(eof_in.as_bytes(), &mut eof_out, &mut eof_rw, |id| {
                eof_cap.push(id.to_string());
            });
        assert!(!eof_bp);
        assert_eq!(eof_cap, vec!["S_eof"]);
        assert!(
            !eof_out.ends_with(b"\n"),
            "EOF line without trailing newline must not gain a spurious newline"
        );
        let eof_val: serde_json::Value = serde_json::from_slice(&eof_out).unwrap();
        assert_eq!(eof_val["result"]["conversation_id"], "S_old");

        // 1c. BrokenPipe writer returns broken_pipe=true.
        struct BrokenPipeWriter;
        impl Write for BrokenPipeWriter {
            fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "broken pipe",
                ))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut bp_rw = AliasStreamRewriter::new(ShimTool::Claude, "CL_old".into(), None);
        let mut bp_writer = BrokenPipeWriter;
        let is_bp = stream_rewrite_aliased_stdout(
            b"{\"type\":\"system\",\"session_id\":\"CL_new\"}\n".as_slice(),
            &mut bp_writer,
            &mut bp_rw,
            |_| {},
        );
        assert!(is_bp, "BrokenPipe write must return true");

        // 2. Codex: rewrites top-level thread_id, session_id, and payload.id ONLY when type == "session_meta".
        let mut codex_rw = AliasStreamRewriter::new(ShimTool::Codex, "C_old".into(), None);
        let mut codex_cap = Vec::new();
        let codex_in = concat!(
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"C_new\"}}\n",
            "{\"type\":\"thread.started\",\"thread_id\":\"C_new\"}\n",
            "{\"type\":\"item.completed\",\"payload\":{\"id\":\"C_new\",\"text\":\"C_new\"}}\n",
        );
        let mut codex_out = Vec::new();
        stream_rewrite_aliased_stdout(codex_in.as_bytes(), &mut codex_out, &mut codex_rw, |id| {
            codex_cap.push(id.to_string());
        });
        assert_eq!(codex_cap, vec!["C_new"]);
        let clines: Vec<&str> = std::str::from_utf8(&codex_out).unwrap().lines().collect();
        let c0: serde_json::Value = serde_json::from_str(clines[0]).unwrap();
        assert_eq!(c0["payload"]["id"], "C_old");
        let c1: serde_json::Value = serde_json::from_str(clines[1]).unwrap();
        assert_eq!(c1["thread_id"], "C_old");
        let c2: serde_json::Value = serde_json::from_str(clines[2]).unwrap();
        assert_eq!(
            c2["payload"]["id"], "C_new",
            "payload.id must NOT be touched unless type == session_meta"
        );
        assert_eq!(c2["payload"]["text"], "C_new");

        // 3. Claude / Gemini: rewrites top-level session_id and sessionId only.
        let mut claude_rw = AliasStreamRewriter::new(ShimTool::Claude, "CL_old".into(), None);
        let claude_in = "{\"type\":\"system\",\"session_id\":\"CL_new\",\"sessionId\":\"CL_new\",\"message\":\"CL_new\"}\n";
        let mut claude_out = Vec::new();
        stream_rewrite_aliased_stdout(
            claude_in.as_bytes(),
            &mut claude_out,
            &mut claude_rw,
            |_| {},
        );
        let clv: serde_json::Value = serde_json::from_slice(&claude_out).unwrap();
        assert_eq!(clv["session_id"], "CL_old");
        assert_eq!(clv["sessionId"], "CL_old");
        assert_eq!(clv["message"], "CL_new");

        // 4. Oversized line (> 4 MiB) passes through verbatim without OOM/panic, and subsequent
        //    normal JSON line is still rewritten cleanly.
        let mut big_rw =
            AliasStreamRewriter::new(ShimTool::Antigravity, "S_old".into(), Some("S_new".into()));
        let mut big_input = Vec::with_capacity(MAX_PROXY_JSON_LINE_BYTES + 2048);
        big_input.extend_from_slice(b"{\"conversation_id\":\"S_new\",\"pad\":\"");
        big_input.resize(MAX_PROXY_JSON_LINE_BYTES + 128, b'a');
        big_input.extend_from_slice(b"\"}\n{\"conversation_id\":\"S_new\"}\n");
        let mut big_out = Vec::new();
        stream_rewrite_aliased_stdout(&big_input[..], &mut big_out, &mut big_rw, |_| {});
        assert!(
            big_out.ends_with(b"{\"conversation_id\":\"S_old\"}\n"),
            "normal line following oversized passthrough line must still be rewritten"
        );
        assert!(big_out.len() > MAX_PROXY_JSON_LINE_BYTES);
    }

    #[test]
    fn claude_headless_gate_and_flag_normalization_enforce_print_and_preserve_flags() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let src_cfg = root.join("claude-a");
        fs::create_dir_all(src_cfg.join("sessions")).unwrap();
        let sid = "claude-flag-test-01";
        fs::write(src_cfg.join("sessions").join(format!("{sid}.json")), b"{}").unwrap();

        let mk = |xs: &[&str]| xs.iter().map(OsString::from).collect::<Vec<_>>();

        // 1. `--print --verbose --output-format stream-json --resume <id> -- <prompt>`
        let args_verbose = mk(&[
            "--print",
            "--verbose",
            "--output-format",
            "stream-json",
            "--resume",
            sid,
            "--",
            "ship the fix",
        ]);
        let rw_verbose = rewrite_args_for_seamless_rollover(
            ShimTool::Claude,
            &args_verbose,
            sid,
            &src_cfg,
            sid,
            "Claude B",
        )
        .expect("--print --verbose must roll over");
        let s_verbose: Vec<String> = rw_verbose
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(s_verbose[0], "--print");
        assert_eq!(s_verbose[1], "--verbose");
        assert!(!s_verbose.iter().any(|a| a == "--resume"));
        assert!(s_verbose.last().unwrap().ends_with("ship the fix"));

        // 2. `--print --output-format=stream-json --resume <id> -- <prompt>`
        let args_eq = mk(&[
            "--print",
            "--output-format=stream-json",
            "--resume",
            sid,
            "--",
            "eq prompt",
        ]);
        let rw_eq = rewrite_args_for_seamless_rollover(
            ShimTool::Claude,
            &args_eq,
            sid,
            &src_cfg,
            sid,
            "Claude B",
        )
        .expect("--print --output-format=stream-json must not mistake flag for prompt");
        let s_eq: Vec<String> = rw_eq
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(s_eq[1], "--output-format=stream-json");
        assert!(s_eq.last().unwrap().ends_with("eq prompt"));

        // 3. `--print --fork-session --output-format stream-json --resume <id> -- <prompt>`
        let args_fork = mk(&[
            "--print",
            "--fork-session",
            "--output-format",
            "stream-json",
            "--resume",
            sid,
            "--",
            "forked prompt",
        ]);
        let rw_fork = rewrite_args_for_seamless_rollover(
            ShimTool::Claude,
            &args_fork,
            sid,
            &src_cfg,
            sid,
            "Claude B",
        )
        .expect("--print --fork-session must not mistake --fork-session for prompt");
        let s_fork: Vec<String> = rw_fork
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(s_fork[1], "--fork-session");
        assert!(s_fork.last().unwrap().ends_with("forked prompt"));

        // 4. Missing `-p`/`--print`: MUST fail closed!
        let args_no_print = mk(&["--output-format", "stream-json", "--resume", sid]);
        assert!(!is_supported_headless_json_turn(
            ShimTool::Claude,
            &args_no_print
        ));
        assert!(
            rewrite_args_for_seamless_rollover(
                ShimTool::Claude,
                &args_no_print,
                sid,
                &src_cfg,
                sid,
                "Claude B",
            )
            .is_none()
        );

        // 5. `--prompt` is NOT a valid Claude CLI flag and cannot satisfy `-p`/`--print`.
        let args_bad_prompt = mk(&[
            "--output-format",
            "stream-json",
            "--resume",
            sid,
            "--prompt",
            "hi",
        ]);
        assert!(!is_supported_headless_json_turn(
            ShimTool::Claude,
            &args_bad_prompt
        ));
        assert!(
            rewrite_args_for_seamless_rollover(
                ShimTool::Claude,
                &args_bad_prompt,
                sid,
                &src_cfg,
                sid,
                "Claude B",
            )
            .is_none()
        );

        // 6. Symlinked Claude project dir and symlinked .jsonl must be rejected in session_exists_in_profile.
        #[cfg(unix)]
        {
            let cl_sym = root.join("claude-sym");
            let outside_proj = root.join("outside-proj");
            let outside_file = root.join("outside.jsonl");
            fs::create_dir_all(cl_sym.join("projects/real-proj")).unwrap();
            fs::create_dir_all(&outside_proj).unwrap();
            fs::write(outside_proj.join("sym-dir-sess.jsonl"), b"{}\n").unwrap();
            fs::write(&outside_file, b"{}\n").unwrap();
            std::os::unix::fs::symlink(&outside_proj, cl_sym.join("projects/sym-proj")).unwrap();
            std::os::unix::fs::symlink(
                &outside_file,
                cl_sym.join("projects/real-proj/sym-file-sess.jsonl"),
            )
            .unwrap();
            assert!(!session_exists_in_profile(
                ShimTool::Claude,
                &cl_sym,
                "sym-dir-sess"
            ));
            assert!(!session_exists_in_profile(
                ShimTool::Claude,
                &cl_sym,
                "sym-file-sess"
            ));
        }
    }

    #[test]
    fn codex_shared_resume_parser_handles_flags_after_resume_and_rejects_profile_exec_spoof() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let src_cfg = root.join("codex-a");
        fs::create_dir_all(src_cfg.join("sessions")).unwrap();
        let sid = "019ab123-4567-7890-abcd-ef0123456789";

        let mk = |xs: &[&str]| xs.iter().map(OsString::from).collect::<Vec<_>>();
        let args = mk(&[
            "exec",
            "--json",
            "resume",
            "-m",
            "gpt-5.3-codex",
            sid,
            "--",
            "continue work",
        ]);

        // 1. Extraction finds `<id>`, NOT `-m` or `gpt-5.3-codex`.
        assert_eq!(
            extract_resumed_session_id(ShimTool::Codex, &args).as_deref(),
            Some(sid)
        );

        // 2. Turn 2 session-ID replacement replaces `<id>` in place and keeps `-m gpt-5.3-codex -- continue work`.
        let replaced =
            rewrite_args_replace_session_id(ShimTool::Codex, &args, sid, "codex-real-b-002")
                .expect("Turn 2 replace must succeed");
        let r_str: Vec<String> = replaced
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            r_str,
            vec![
                "exec",
                "--json",
                "resume",
                "-m",
                "gpt-5.3-codex",
                "codex-real-b-002",
                "--",
                "continue work"
            ]
        );

        // 3. Seamless rollover strips `resume` and `<id>`, preserves `-m gpt-5.3-codex --`, and rewrites prompt.
        let rolled = rewrite_args_for_seamless_rollover(
            ShimTool::Codex,
            &args,
            sid,
            &src_cfg,
            sid,
            "Codex B",
        )
        .expect("Codex rollover with -m after resume must succeed");
        let ro_str: Vec<String> = rolled
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            &ro_str[..5],
            &["exec", "--json", "-m", "gpt-5.3-codex", "--"]
        );
        assert!(ro_str[5].ends_with("continue work"));

        // 4. `--profile exec` MUST NOT spoof `exec`!
        let spoof = mk(&["--profile", "exec", "--json", "resume", sid, "hi"]);
        assert!(!has_codex_exec_json_output(&spoof));
        assert!(!is_supported_headless_json_turn(ShimTool::Codex, &spoof));
        assert!(rewrite_args_replace_session_id(ShimTool::Codex, &spoof, sid, "new-id").is_none());
        assert!(
            rewrite_args_for_seamless_rollover(
                ShimTool::Codex,
                &spoof,
                sid,
                &src_cfg,
                sid,
                "Codex B",
            )
            .is_none()
        );
    }

    #[test]
    fn deleted_alias_target_or_profile_fails_closed_never_resurrecting_stale_account_a() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("home");
        let data = root.join("data");
        let cfg_a = data.join("profiles/agy-a/.gemini/antigravity-cli");
        let cfg_b = data.join("profiles/agy-b/.gemini/antigravity-cli");
        let cfg_c = data.join("profiles/agy-c/.gemini/antigravity-cli");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(cfg_a.join("conversations")).unwrap();
        fs::create_dir_all(cfg_b.join("conversations")).unwrap();
        fs::create_dir_all(cfg_c.join("conversations")).unwrap();

        let sid_a = "sess-stale-a-001";
        let sid_b = "sess-active-b-002";
        fs::write(
            cfg_a.join("conversations").join(format!("{sid_a}.db")),
            b"a",
        )
        .unwrap();
        let db_b = cfg_b.join("conversations").join(format!("{sid_b}.db"));
        fs::write(&db_b, b"b").unwrap();

        upsert_maestro_session_alias(
            &data,
            MaestroSessionAlias {
                tool: ShimTool::Antigravity,
                virtual_session_id: sid_a.into(),
                real_session_id: sid_b.into(),
                account_key: "private:antigravity:agy-b".into(),
                config_root: cfg_b.clone(),
                updated_at_ms: 1_000,
            },
        )
        .unwrap();

        let args: Vec<OsString> = [
            "--output-format",
            "stream-json",
            "--conversation",
            sid_a,
            "-p",
            "continue",
        ]
        .iter()
        .map(OsString::from)
        .collect();

        // 1. Delete S_b on profile B while stale S_a still exists on A.
        fs::remove_file(&db_b).unwrap();
        for (dest_key, dest_cfg, label) in [
            ("private:antigravity:agy-b", &cfg_b, "Agy B"),
            ("private:antigravity:agy-c", &cfg_c, "Agy C"),
            ("private:antigravity:agy-a", &cfg_a, "Agy A"),
        ] {
            for native in [false, true] {
                let outcome = resolve_cross_account_resume(
                    ShimTool::Antigravity,
                    &data,
                    &home,
                    dest_key,
                    dest_cfg,
                    label,
                    &args,
                    true,
                    native,
                );
                assert!(
                    matches!(outcome, CrossAccountResumeOutcome::Blocked(_)),
                    "deleted S_b must fail closed (dest={label}, native={native}), got {outcome:?}"
                );
            }
        }

        // 2. Delete entire profile B directory while stale S_a still exists on A.
        fs::remove_dir_all(data.join("profiles/agy-b")).unwrap();
        for (dest_key, dest_cfg, label) in [
            ("private:antigravity:agy-c", &cfg_c, "Agy C"),
            ("private:antigravity:agy-a", &cfg_a, "Agy A"),
        ] {
            for native in [false, true] {
                let outcome = resolve_cross_account_resume(
                    ShimTool::Antigravity,
                    &data,
                    &home,
                    dest_key,
                    dest_cfg,
                    label,
                    &args,
                    true,
                    native,
                );
                assert!(
                    matches!(outcome, CrossAccountResumeOutcome::Blocked(_)),
                    "deleted profile B must fail closed (dest={label}, native={native}), got {outcome:?}"
                );
            }
        }
    }

    #[test]
    fn alias_store_handles_20_concurrent_threads_without_lost_updates() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let data = root.join("data");
        let cfg = data.join("profiles/acct-b/.gemini/antigravity-cli");
        fs::create_dir_all(&cfg).unwrap();

        std::thread::scope(|s| {
            let mut handles = Vec::new();
            for i in 0..20usize {
                let data_ref = &data;
                let cfg_ref = &cfg;
                handles.push(s.spawn(move || {
                    upsert_maestro_session_alias(
                        data_ref,
                        MaestroSessionAlias {
                            tool: ShimTool::Antigravity,
                            virtual_session_id: format!("concurrent-virt-{i:02}"),
                            real_session_id: format!("concurrent-real-{i:02}"),
                            account_key: "private:antigravity:b".into(),
                            config_root: cfg_ref.clone(),
                            updated_at_ms: 10_000 + i as i64,
                        },
                    )
                    .unwrap();
                }));
            }
            for h in handles {
                h.join().unwrap();
            }
        });

        let loaded = read_maestro_session_aliases(&data)
            .unwrap()
            .expect("aliases store must exist");
        assert_eq!(
            loaded.aliases.len(),
            20,
            "all 20 concurrent upserts must persist without lost updates"
        );
        for i in 0..20usize {
            let key = maestro_session_alias_key(
                ShimTool::Antigravity,
                &format!("concurrent-virt-{i:02}"),
            );
            assert_eq!(
                loaded.aliases.get(&key).map(|e| e.real_session_id.as_str()),
                Some(format!("concurrent-real-{i:02}").as_str())
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn os_home_dir_recovers_from_erange_and_never_falls_back_to_ambient_home() {
        let expected = os_home_dir().expect("real OS home from getpwuid_r");
        // Tiny initial buffer (4 bytes) forces repeated ERANGE exponential growth before succeeding.
        let grown = unix_os_home_dir_with_buf(4, 1024 * 1024).expect("must grow buffer on ERANGE");
        assert_eq!(grown, expected);

        // Capping max_cap below passwd buffer requirement returns None rather than falling back to $HOME.
        assert_eq!(unix_os_home_dir_with_buf(2, 4), None);

        // Platform data_dir_for_os_home anchors deterministically to OS home without reading XDG_DATA_HOME/HOME.
        let fake_os_home = Path::new("/home/alice");
        #[cfg(target_os = "macos")]
        assert_eq!(
            data_dir_for_os_home(fake_os_home),
            PathBuf::from("/home/alice/Library/Application Support/dev.Trogdor.Trogdor")
        );
        #[cfg(all(unix, not(target_os = "macos")))]
        assert_eq!(
            data_dir_for_os_home(fake_os_home),
            PathBuf::from("/home/alice/.local/share/trogdor")
        );
        assert_eq!(
            default_data_dir_from_os_home().unwrap(),
            data_dir_for_os_home(&expected)
        );
    }

    #[test]
    fn trogdor_managed_home_isolates_tool_a_without_leaking_or_blocking_tool_b() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let real_home = root.join("real-home");
        let data = root.join("data");
        let agy_profile = data.join("profiles/agy-1");
        let grok_profile = data.join("profiles/grok-2");
        let claude_profile = data.join("profiles/claude-3");
        fs::create_dir_all(agy_profile.join(".gemini/antigravity-cli")).unwrap();
        fs::create_dir_all(grok_profile.join(".grok")).unwrap();
        fs::create_dir_all(&claude_profile).unwrap();
        fs::create_dir_all(real_home.join(".claude")).unwrap();

        let now = 1_700_000_000_000;
        set_default(
            &data,
            &real_home,
            ShimTool::Antigravity,
            ToolDefault {
                account_key: "private:antigravity:agy-1".into(),
                label: "AGY 1".into(),
                env_home: agy_profile.clone(),
                config_root: agy_profile.join(".gemini/antigravity-cli"),
                set_at_ms: now,
            },
            None,
            now,
        )
        .unwrap();
        set_default(
            &data,
            &real_home,
            ShimTool::Grok,
            ToolDefault {
                account_key: "private:grok:grok-2".into(),
                label: "Grok 2".into(),
                env_home: grok_profile.clone(),
                config_root: grok_profile.join(".grok"),
                set_at_ms: now,
            },
            None,
            now,
        )
        .unwrap();
        set_default(
            &data,
            &real_home,
            ShimTool::Claude,
            ToolDefault {
                account_key: "private:claude:claude-3".into(),
                label: "Claude 3".into(),
                env_home: claude_profile.clone(),
                config_root: claude_profile.clone(),
                set_at_ms: now,
            },
            None,
            now,
        )
        .unwrap();

        // 1. Launching Antigravity tags TROGDOR_MANAGED_HOME and TROGDOR_MANAGED_TOOL=antigravity.
        let (agy_cmd, agy_warn) = build_shim_command_with_env(
            ShimTool::Antigravity,
            &data,
            &real_home,
            Path::new("/usr/bin/true"),
            &[],
            0,
            |k| match k {
                "HOME" => Some(real_home.as_os_str().to_os_string()),
                _ => None,
            },
        );
        assert!(agy_warn.is_none());
        let env_map = |c: &Command| -> std::collections::HashMap<String, Option<OsString>> {
            c.get_envs()
                .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(OsStr::to_os_string)))
                .collect()
        };
        let agy_envs = env_map(&agy_cmd);
        assert_eq!(
            agy_envs
                .get(TROGDOR_MANAGED_HOME_ENV)
                .and_then(Clone::clone),
            Some(agy_profile.as_os_str().to_os_string())
        );
        assert_eq!(
            agy_envs
                .get(TROGDOR_MANAGED_TOOL_ENV)
                .and_then(Clone::clone),
            Some(OsString::from("antigravity"))
        );

        // 2. From inside Antigravity's isolated HOME, invoking Grok routes Grok to grok_profile
        //    (NOT misclassified as caller_explicit_override!) and strips Antigravity vars.
        let child_env = |k: &str| -> Option<OsString> {
            match k {
                "HOME" => Some(agy_profile.as_os_str().to_os_string()),
                "TROGDOR_MANAGED_HOME" => Some(agy_profile.as_os_str().to_os_string()),
                "TROGDOR_MANAGED_TOOL" => Some(OsString::from("antigravity")),
                "TROGDOR_SHIM_PINNED_TOOL" => Some(OsString::from("antigravity")),
                "AGY_CONFIG_DIR" => Some(agy_profile.join(".gemini/config").into_os_string()),
                _ => None,
            }
        };
        let (grok_cmd, grok_warn) = build_shim_command_with_env(
            ShimTool::Grok,
            &data,
            &real_home,
            Path::new("/usr/bin/true"),
            &[],
            1,
            child_env,
        );
        assert!(grok_warn.is_none());
        let grok_envs = env_map(&grok_cmd);
        assert_eq!(
            grok_envs.get("HOME").and_then(Clone::clone),
            Some(grok_profile.as_os_str().to_os_string()),
            "Grok must route to its own isolated profile, not inherit Antigravity's HOME"
        );
        assert_eq!(
            grok_envs
                .get(TROGDOR_MANAGED_TOOL_ENV)
                .and_then(Clone::clone),
            Some(OsString::from("grok"))
        );
        assert_eq!(grok_envs.get("AGY_CONFIG_DIR"), Some(&None));

        // 3. From inside Antigravity's isolated HOME, invoking Claude resets HOME back to real_home
        //    and sets CLAUDE_CONFIG_DIR to claude_profile.
        let (claude_cmd, claude_warn) = build_shim_command_with_env(
            ShimTool::Claude,
            &data,
            &real_home,
            Path::new("/usr/bin/true"),
            &[],
            1,
            child_env,
        );
        assert!(claude_warn.is_none());
        let claude_envs = env_map(&claude_cmd);
        assert_eq!(
            claude_envs.get("HOME").and_then(Clone::clone),
            Some(real_home.as_os_str().to_os_string()),
            "Claude must have HOME reset back to real_home_canon"
        );
        assert_eq!(
            claude_envs.get("CLAUDE_CONFIG_DIR").and_then(Clone::clone),
            Some(claude_profile.as_os_str().to_os_string())
        );
        assert_eq!(claude_envs.get(TROGDOR_MANAGED_HOME_ENV), Some(&None));

        #[cfg(target_os = "macos")]
        {
            profiles::delete_isolated_keychain_passphrase(&agy_profile);
            profiles::delete_isolated_keychain_passphrase(&grok_profile);
        }
    }

    #[test]
    fn candidate_other_profile_roots_discovers_sorted_profiles_past_150_home_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("crowded-home");
        let data = root.join("data");
        let dest = home.join(".claude");
        fs::create_dir_all(&dest).unwrap();
        fs::create_dir_all(&data).unwrap();

        // Populate >180 unrelated dotfiles/directories in $HOME so unsorted read_dir().take(128) would miss profiles.
        for idx in 0..185usize {
            fs::create_dir_all(home.join(format!(".noise-entry-{idx:04}"))).unwrap();
        }
        let claude_z = home.join(".claude-zeta");
        let claude_a = home.join(".claude-alpha");
        fs::create_dir_all(&claude_z).unwrap();
        fs::create_dir_all(&claude_a).unwrap();

        // Also populate >150 unrelated directories inside ~/.crew-homes plus both prefixed and unprefixed valid crew homes.
        let crew_homes = home.join(".crew-homes");
        for idx in 0..155usize {
            fs::create_dir_all(crew_homes.join(format!("unrelated-{idx:04}"))).unwrap();
        }
        let crew_prefixed = crew_homes.join("claude-team");
        let crew_custom = crew_homes.join("work-bench");
        fs::create_dir_all(crew_prefixed.join(".claude")).unwrap();
        fs::create_dir_all(crew_custom.join(".claude")).unwrap();

        let candidates = candidate_other_profile_roots(ShimTool::Claude, &data, &home, &dest);
        let pos_a = candidates
            .iter()
            .position(|p| p == &claude_a)
            .expect("must discover ~/.claude-alpha past 185 noise entries");
        let pos_z = candidates
            .iter()
            .position(|p| p == &claude_z)
            .expect("must discover ~/.claude-zeta past 185 noise entries");
        assert!(
            pos_a < pos_z,
            "home candidates must be sorted deterministically"
        );
        assert!(candidates.contains(&crew_prefixed.join(".claude")));
        assert!(candidates.contains(&crew_custom.join(".claude")));
    }

    #[test]
    fn record_maestro_turn_serializes_concurrent_increments_and_blocks_stale_pid_clobber() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().canonicalize().unwrap().join("data");
        let agent_id = "agent-concurrent-01";

        // 1. 16 threads x 10 turns = 160 atomic increments with zero lost counts.
        std::thread::scope(|s| {
            let mut handles = Vec::new();
            for t in 0..16usize {
                let data_ref = &data;
                handles.push(s.spawn(move || {
                    for step in 0..10usize {
                        record_maestro_turn(
                            data_ref,
                            &MaestroTurnRecord {
                                agent_id: agent_id.into(),
                                tab_id: Some(format!("tab-{t}")),
                                query_source: Some("user".into()),
                                tool: ShimTool::Claude,
                                account_key: Some("private:claude:work".into()),
                                account_label: Some("Work".into()),
                                config_root: None,
                                pid: 10_000 + t as u32,
                                turn_started_at_ms: 1_700_000_000_000
                                    + (step as i64 * 10)
                                    + t as i64,
                                turn_count: 1,
                            },
                        )
                        .unwrap();
                    }
                }));
            }
            for h in handles {
                h.join().unwrap();
            }
        });

        let after_burst = read_maestro_turn_record(&data, agent_id).expect("turn record exists");
        assert_eq!(
            after_burst.turn_count, 160,
            "zero turn increments may be lost"
        );
        assert!(
            maestro_turns_dir(&data).join(".turns.lock").is_file(),
            ".turns.lock must guard maestro-turns mutations"
        );

        // 2. Write a newer live turn (ts = 2_000_000_000_000, pid = live_pid), then write a stale
        //    older turn (ts = 1_999_999_000_000, pid = 999_999). The newer live PID/timestamp must
        //    be preserved while turn_count still increments cleanly!
        let live_pid = std::process::id();
        record_maestro_turn(
            &data,
            &MaestroTurnRecord {
                agent_id: agent_id.into(),
                tab_id: Some("tab-live".into()),
                query_source: Some("user".into()),
                tool: ShimTool::Claude,
                account_key: Some("private:claude:live".into()),
                account_label: Some("Live".into()),
                config_root: None,
                pid: live_pid,
                turn_started_at_ms: 2_000_000_000_000,
                turn_count: 1,
            },
        )
        .unwrap();
        record_maestro_turn(
            &data,
            &MaestroTurnRecord {
                agent_id: agent_id.into(),
                tab_id: Some("tab-stale".into()),
                query_source: Some("user".into()),
                tool: ShimTool::Claude,
                account_key: Some("private:claude:stale".into()),
                account_label: Some("Stale".into()),
                config_root: None,
                pid: 999_999,
                turn_started_at_ms: 1_999_999_000_000,
                turn_count: 1,
            },
        )
        .unwrap();

        let final_rec = read_maestro_turn_record(&data, agent_id).unwrap();
        assert_eq!(final_rec.turn_count, 162);
        assert_eq!(
            final_rec.pid, live_pid,
            "stale turn write must not clobber newer live PID"
        );
        assert_eq!(final_rec.turn_started_at_ms, 2_000_000_000_000);
        assert_eq!(final_rec.tab_id.as_deref(), Some("tab-live"));
        assert_eq!(
            final_rec.account_key.as_deref(),
            Some("private:claude:live")
        );
    }

    #[test]
    fn record_maestro_turn_evicts_oldest_dead_pid_when_cap_reached() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().canonicalize().unwrap();
        let turns_dir = maestro_turns_dir(&data);
        fs::create_dir_all(&turns_dir).unwrap();

        let live_pid = std::process::id();
        let now = crate::now_ms();
        for i in 0..MAX_MAESTRO_AGENT_ROUTES {
            let (pid, ts) = if i == 0 {
                (live_pid, now)
            } else {
                (999_900 + i as u32, now - 100_000 + i as i64)
            };
            let rec = MaestroTurnRecord {
                agent_id: format!("agent-cap-{i:04}"),
                tab_id: None,
                query_source: Some("user".into()),
                tool: ShimTool::Antigravity,
                account_key: None,
                account_label: None,
                config_root: None,
                pid,
                turn_started_at_ms: ts,
                turn_count: 1,
            };
            fs::write(
                turns_dir.join(format!("{}.json", rec.agent_id)),
                serde_json::to_vec(&rec).unwrap(),
            )
            .unwrap();
        }

        record_maestro_turn(
            &data,
            &MaestroTurnRecord {
                agent_id: "vibes-antigravity-new".into(),
                tab_id: None,
                query_source: Some("user".into()),
                tool: ShimTool::Antigravity,
                account_key: Some("crew:antigravity:antigravity-local".into()),
                account_label: Some("Local CLI".into()),
                config_root: None,
                pid: live_pid,
                turn_started_at_ms: 2_000_000_000_000,
                turn_count: 1,
            },
        )
        .unwrap();

        assert!(read_maestro_turn_record(&data, "agent-cap-0000").is_some());
        assert!(read_maestro_turn_record(&data, "agent-cap-0001").is_none());
        assert!(read_maestro_turn_record(&data, "vibes-antigravity-new").is_some());
    }
}
