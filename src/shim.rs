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
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

pub const SCHEMA_VERSION: u32 = 1;
pub const MAX_DEFAULTS_BYTES: usize = 16 * 1024;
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

/// Resolve the real OS user home directory ignoring caller-overridden `$HOME` on Unix (`getpwuid_r`).
pub fn os_home_dir() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::ffi::CStr;
        use std::os::unix::ffi::OsStrExt;
        let uid = unsafe { libc::geteuid() };
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::zeroed();
        let mut buf = vec![0u8; 4096];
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
        if rc == 0 && !res.is_null() {
            let dir_ptr = unsafe { (*res).pw_dir };
            if !dir_ptr.is_null() {
                let bytes = unsafe { CStr::from_ptr(dir_ptr) }.to_bytes();
                if !bytes.is_empty() {
                    let p = PathBuf::from(OsStr::from_bytes(bytes));
                    if p.is_absolute() {
                        return Some(p);
                    }
                }
            }
        }
    }
    directories_next::BaseDirs::new().map(|d| d.home_dir().to_path_buf())
}

/// Resolve Trogdor's default data directory anchored to `os_home_dir()` so untrusted `$HOME`
/// overrides cannot redirect `active-defaults.json`.
pub fn default_data_dir_from_os_home() -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    if let Some(home) = os_home_dir() {
        return Ok(home.join("Library/Application Support/dev.Trogdor.Trogdor"));
    }
    profiles::default_data_dir()
}

pub fn defaults_path(data_dir: &Path) -> PathBuf {
    data_dir.join("active-defaults.json")
}

fn defaults_lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join("active-defaults.lock")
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

fn clean_label(raw: &str, max_chars: usize) -> Result<String> {
    let clean: String = raw
        .chars()
        .filter(|c| !c.is_control())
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
            && !label.chars().any(char::is_control),
        "Invalid account label."
    );
    Ok(())
}

fn validate_account_key(key: &str) -> Result<()> {
    ensure!(
        !key.is_empty()
            && key.len() <= 160
            && !key.chars().any(char::is_control)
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

/// Atomically persist a system-wide default for `tool`.
/// If `expected_tool_set_at_ms` is `Some(expected)`, aborts cleanly if `tool`'s current entry
/// `set_at_ms` differs from `expected` (per-tool CAS so unrelated tool flips never self-cancel).
pub fn set_default(
    data_dir: &Path,
    home: &Path,
    tool: ShimTool,
    mut entry: ToolDefault,
    expected_tool_set_at_ms: Option<Option<i64>>,
    now_ms: i64,
) -> Result<ActiveDefaults> {
    entry.label = clean_label(&entry.label, 80)?;
    let (env_canon, cfg_canon) = validate_tool_default(data_dir, home, tool, &entry)?;
    entry.env_home = env_canon;
    entry.config_root = cfg_canon;
    entry.set_at_ms = now_ms;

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
    Ok(current)
}

/// Atomically clear one tool's system default (`Some(tool)`) or all defaults (`None`).
/// Recovers cleanly if `active-defaults.json` is a regular non-symlink corrupt file.
pub fn clear_default(
    data_dir: &Path,
    tool: Option<ShimTool>,
    now_ms: i64,
) -> Result<ActiveDefaults> {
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
    Ok(current)
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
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
    match tool {
        ShimTool::Claude => has_nonempty_env(get_env("CLAUDE_CONFIG_DIR").as_deref()),
        ShimTool::Codex => has_nonempty_env(get_env("CODEX_HOME").as_deref()),
        ShimTool::Antigravity => {
            has_nonempty_env(get_env("AGY_CONFIG_DIR").as_deref())
                || path_differs_from_home(get_env("HOME").as_deref(), real_home_canon)
        }
        ShimTool::Grok => {
            has_nonempty_env(get_env("GROK_HOME").as_deref())
                || path_differs_from_home(get_env("HOME").as_deref(), real_home_canon)
        }
        ShimTool::Gemini => {
            has_nonempty_env(get_env("GEMINI_CLI_HOME").as_deref())
                || has_nonempty_env(get_env("GEMINI_CONFIG_DIR").as_deref())
                || path_differs_from_home(get_env("HOME").as_deref(), real_home_canon)
        }
    }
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
    let mut cmd = Command::new(real_bin);
    cmd.args(args);
    cmd.env("TROGDOR_SHIM_DEPTH", depth.saturating_add(1).to_string());

    if is_truthy_env(get_env("TROGDOR_BYPASS_SHIM").as_deref())
        || is_truthy_env(get_env("TROGDOR_SHIM_BYPASS").as_deref())
    {
        return (cmd, None);
    }

    let real_home_canon = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    if caller_explicit_override(tool, &real_home_canon, &get_env) {
        return (cmd, None);
    }

    let defaults = match read_defaults(data_dir) {
        Ok(Some(d)) => d,
        Ok(None) => return (cmd, None),
        Err(err) => {
            return (
                cmd,
                Some(format!(
                    "Trogdor shim warning: could not read active-defaults.json ({err}); running native {}. Run 'trogdor shims clear' or set TROGDOR_BYPASS_SHIM=1.",
                    tool.binary_name()
                )),
            );
        }
    };

    let Some(entry) = defaults.get(tool) else {
        return (cmd, None);
    };

    let (env_canon, _cfg_canon) = match validate_tool_default(data_dir, home, tool, entry) {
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
            );
        }
    };

    match tool {
        ShimTool::Claude => {
            // Preserve macOS Keychain default namespace ("Claude Code-credentials") for native ~/.claude.
            if env_canon == real_home_canon.join(ShimTool::Claude.native_rel()) {
                cmd.env_remove("CLAUDE_CONFIG_DIR");
            } else {
                cmd.env("CLAUDE_CONFIG_DIR", &env_canon);
            }
        }
        ShimTool::Codex => {
            cmd.env("CODEX_HOME", &env_canon);
        }
        ShimTool::Antigravity => {
            let is_isolated = env_canon != real_home_canon;
            if is_isolated {
                cmd.env("HOME", &env_canon).env("USERPROFILE", &env_canon);
                maybe_inherit_gitconfig(&mut cmd, &real_home_canon, &get_env);
            }
            cmd.env("AGY_CONFIG_DIR", env_canon.join(".gemini/config"));
            cmd.env(
                "ANTIGRAVITY_APP_DATA_DIR",
                env_canon.join(".gemini/antigravity-cli"),
            );
            if antigravity_uses_file_token_storage(&env_canon, Some(&real_home_canon)) {
                cmd.env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");
            } else {
                cmd.env_remove("AGY_CLI_FORCE_FILE_TOKEN_STORAGE");
            }
        }
        ShimTool::Grok | ShimTool::Gemini => {
            if env_canon != real_home_canon {
                cmd.env("HOME", &env_canon).env("USERPROFILE", &env_canon);
                maybe_inherit_gitconfig(&mut cmd, &real_home_canon, &get_env);
            }
        }
    }

    cmd.env("TROGDOR_SHIM_PINNED_TOOL", tool.provider_key());
    cmd.env("TROGDOR_SHIM_ACCOUNT", &entry.account_key);
    (cmd, None)
}

fn maybe_inherit_gitconfig<F>(cmd: &mut Command, real_home_canon: &Path, get_env: &F)
where
    F: Fn(&str) -> Option<OsString>,
{
    if has_nonempty_env(get_env("GIT_CONFIG_GLOBAL").as_deref()) {
        return;
    }
    let gitconfig = real_home_canon.join(".gitconfig");
    if fs::symlink_metadata(&gitconfig).is_ok_and(|m| !profiles::is_link(&m) && m.is_file()) {
        cmd.env("GIT_CONFIG_GLOBAL", gitconfig);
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
    let (mut cmd, warning) =
        build_shim_command_with_env(tool, data_dir, &home, &real_bin, args, depth, |k| {
            std::env::var_os(k)
        });
    if let Some(msg) = warning {
        eprintln!("{msg}");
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

fn atomic_replace_rc(path: &Path, content: &str, preserve_mode: Option<u32>) -> Result<()> {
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
        opts.mode(preserve_mode.unwrap_or(0o644));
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

const PATH_PROBE_START: &[u8] = b"__TROGDOR_PATH_START__";
const PATH_PROBE_END: &[u8] = b"__TROGDOR_PATH_END__";
const MAX_PATH_PROBE_BYTES: usize = 64 * 1024;

/// Extract a delimited `PATH` value from potentially noisy interactive shell stdout.
pub fn extract_marked_path(raw: &[u8]) -> Option<OsString> {
    let start_pos = raw
        .windows(PATH_PROBE_START.len())
        .rposition(|w| w == PATH_PROBE_START)?;
    let after_start = &raw[start_pos + PATH_PROBE_START.len()..];
    let end_pos = after_start
        .windows(PATH_PROBE_END.len())
        .position(|w| w == PATH_PROBE_END)?;
    let slice = &after_start[..end_pos];
    if slice.is_empty()
        || slice.len() > 32 * 1024
        || slice.iter().any(|&b| b == 0 || b == b'\n' || b == b'\r')
    {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Some(OsStr::from_bytes(slice).to_os_string())
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(slice).ok().map(OsString::from)
    }
}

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

/// Probe the user's real interactive shell `PATH` with a hard 2.5s deadline, controlling-TTY
/// detachment (`setsid`), clean `PATH`/`ZDOTDIR`/`BASH_ENV`, and unconditional process-group reap.
/// Essential for macOS GUI `.app` launches where LaunchServices omits `~/.zshrc` from `PATH`.
pub fn probe_interactive_shell_path(home: &Path) -> Option<OsString> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let (shell, kind) = allowlisted_interactive_shell()?;
        let mut cmd = Command::new(&shell);
        match kind {
            ShellKind::Zsh => {
                cmd.arg("-l").arg("-i");
            }
            ShellKind::Bash => {
                if cfg!(target_os = "macos") {
                    cmd.arg("-l").arg("-i");
                } else {
                    cmd.arg("-i");
                }
            }
            ShellKind::Sh => {}
        }
        cmd.arg("-c")
            .arg(r#"printf '__TROGDOR_PATH_START__%s__TROGDOR_PATH_END__' "$PATH""#)
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env_remove("ZDOTDIR")
            .env_remove("ENV")
            .env_remove("BASH_ENV")
            .current_dir(home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Detach controlling terminal and start a dedicated session/process group so profile hooks
        // cannot stall on /dev/tty (SIGTTIN/SIGTTOU) and every grandchild is reaped via -pgid.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }

        let mut child = cmd.spawn().ok()?;
        let pgid = i32::try_from(child.id()).ok().filter(|&p| p > 1);
        let mut stdout = child.stdout.take()?;

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut total = 0usize;
            let mut chunk = [0u8; 4096];
            while total < MAX_PATH_PROBE_BYTES {
                let cap = chunk.len().min(MAX_PATH_PROBE_BYTES - total);
                match stdout.read(&mut chunk[..cap]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        total += n;
                        if tx.send(chunk[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });

        let deadline = Instant::now() + Duration::from_millis(2_500);
        let mut buf = Vec::new();
        let mut extracted: Option<OsString> = None;

        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(remaining) {
                Ok(chunk) => {
                    buf.extend_from_slice(&chunk);
                    if let Some(found) = extract_marked_path(&buf) {
                        extracted = Some(found);
                        break;
                    }
                    if buf.len() >= MAX_PATH_PROBE_BYTES {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    extracted = extract_marked_path(&buf);
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
            }
        }

        // Unconditionally reap the entire session/process group BEFORE child.wait() so
        // stdout-inheriting background jobs from .zshrc never hang or linger as orphans.
        drop(rx);
        if let Some(pgid) = pgid {
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        extracted
    }
    #[cfg(not(unix))]
    {
        let _ = home;
        None
    }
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
            "{} resolves to {} ahead of ~/.trogdor/shims. Use Fix PATH (or 'trogdor shims fix-path') to move shims to the end of your shell profile.",
            tool.binary_name(),
            blocker.display()
        ));
    }
    Some(
        "~/.trogdor/shims is not first on your shell PATH. Use Fix PATH (or 'trogdor shims fix-path') to move it to the end of your shell profile."
            .to_string(),
    )
}

/// Inspect live shim installation, PATH resolution, and active defaults across all 5 tools.
/// For GUI launches (where LaunchServices strips `~/.zshrc`), prefer `inspect_status_live`.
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
    } else {
        MasterShimState::NeedsPath
    };

    let path_diagnostic = (master == MasterShimState::NeedsPath)
        .then(|| diagnose_needs_path(home, &tools))
        .flatten();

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

/// Inspect shim status using a clean probe of the user's real interactive shell `PATH`, returning
/// both the `ShimSystemStatus` and the probed `PATH` (for desktop caching across non-PATH edits).
pub fn inspect_status_live_with_path(
    data_dir: &Path,
    home: &Path,
) -> (ShimSystemStatus, Option<OsString>) {
    let probed = probe_interactive_shell_path(home);
    let fallback = std::env::var_os("PATH");
    let effective = probed.as_deref().or(fallback.as_deref());
    let status = inspect_status(data_dir, home, effective);
    (status, probed)
}

/// Inspect shim status using a clean probe of the user's real interactive shell `PATH`.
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
