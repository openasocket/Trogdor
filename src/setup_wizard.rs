//! First-run Setup Wizard state, unified environment scan, guided harness setup,
//! and clean-revert uninstall engine.
//!
//! Reuses existing `discovery`, `shim`, `maestro`, `profiles`, `service`, and `store`
//! helpers without duplicating policy or file-format logic. Never mutates user native
//! provider directories (`~/.claude`, `~/.codex`, `~/.gemini`, `~/.grok`, `~/.antigravity`)
//! and never kills running AI CLI processes.

use crate::{crew, discovery, maestro, profiles, service, shim, store::Store};
use anyhow::{Context, Result, bail, ensure};
use fs2::FileExt;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub const SETUP_STATE_SCHEMA_VERSION: u32 = 1;
pub const SETUP_STATE_FILE: &str = "setup-state.json";
pub const MAX_SETUP_STATE_BYTES: usize = 16 * 1024;
const MAX_PURGE_DEPTH: usize = 32;
const MAX_PURGE_ENTRIES: usize = 10_000;

/// Native provider / Crew directories under `$HOME` that Trogdor must never adopt as a data dir or purge.
const PROTECTED_HOME_DIRS: &[&str] = &[
    ".claude",
    ".codex",
    ".gemini",
    ".grok",
    ".antigravity",
    ".crew-homes",
];

/// Trogdor-owned files directly inside `store.root` eligible for removal on `--purge-data`.
const OWNED_STORE_FILES: &[&str] = &[
    "state.sqlite3",
    "state.sqlite3-wal",
    "state.sqlite3-shm",
    "trogdor.db",
    SETUP_STATE_FILE,
    "active-defaults.json",
    "active-defaults.lock",
    "maestro-agent-routes.json",
    "maestro-agent-routes.lock",
    "monitor.lock",
    "monitor.log",
    "desktop.lock",
    "quota-codex.lock",
    "quota-claude.lock",
    "quota-antigravity.lock",
];

/// Trogdor-owned subdirectories directly inside `store.root` eligible for removal on `--purge-data`.
const OWNED_STORE_DIRS: &[&str] = &[
    "profiles",
    "desktop-profiles",
    "handoffs",
    "conversation-locks",
    "updates",
    "maestro-backups",
    "maestro-turns",
    "native-sign-in",
    "quota-probes",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupState {
    pub schema_version: u32,
    pub completed_at_ms: Option<i64>,
    pub skipped_at_ms: Option<i64>,
    pub last_step: usize,
    pub shims_configured: bool,
    pub maestro_configured: bool,
}

#[derive(Debug, Clone)]
pub struct HarnessScanItem {
    pub tool: shim::ShimTool,
    pub display_name: String,
    pub binary_name: String,
    pub detected_path: Option<PathBuf>,
    pub state: shim::PathResolutionState,
    pub active_default: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EnvironmentScan {
    pub posix_shims_supported: bool,
    pub home_dir: Option<PathBuf>,
    pub crew_detected: bool,
    pub maestro_detected: bool,
    pub maestro_shims_enabled: bool,
    pub shim_status: Option<shim::ShimSystemStatus>,
    pub maestro_status: Option<maestro::MaestroShimStatus>,
    pub harnesses: Vec<HarnessScanItem>,
    pub shell_reload_hint: String,
    pub discovery: discovery::Discovery,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessSetupOutcome {
    pub shims_installed: bool,
    pub path_repaired: bool,
    pub maestro_enabled: bool,
    pub summary: String,
    pub shell_reload_hint: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UninstallOptions {
    pub dry_run: bool,
    pub purge_defaults: bool,
    pub purge_data: bool,
    pub stop_monitor: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetSystemOptions {
    pub dry_run: bool,
    pub remove_extra_profiles: bool,
    pub remove_extra_keychain: bool,
    pub stop_monitor: bool,
    #[serde(default)]
    pub allow_active_desktop: bool,
}

impl Default for ResetSystemOptions {
    fn default() -> Self {
        Self {
            dry_run: true,
            remove_extra_profiles: true,
            remove_extra_keychain: true,
            stop_monitor: true,
            allow_active_desktop: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraProfileTarget {
    pub path: PathBuf,
    pub kind: String,
    pub active_session_home: bool,
    pub keychain_service: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetSystemPlan {
    pub steps: Vec<UninstallStep>,
    pub extra_profiles: Vec<ExtraProfileTarget>,
    pub keychain_services: Vec<String>,
    pub preserves_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetSystemOutcome {
    pub dry_run: bool,
    pub reverted: Vec<String>,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
    pub shell_reload_hint: Option<String>,
    pub next_step_hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallStep {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub will_modify: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallPlan {
    pub steps: Vec<UninstallStep>,
    pub preserves_note: String,
    pub manual_app_removal_hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallOutcome {
    pub dry_run: bool,
    pub reverted: Vec<String>,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
    pub shell_reload_hint: Option<String>,
    pub manual_app_removal_hint: String,
}

pub fn setup_state_path(store: &Store) -> PathBuf {
    setup_state_path_at_data_dir(&store.root)
}

pub fn setup_state_path_at_data_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(SETUP_STATE_FILE)
}

/// Resolve a path to a canonical form even if its tail components do not exist yet,
/// by canonicalizing the deepest existing ancestor and re-appending the remaining suffix.
fn resolve_existing_prefix(path: &Path) -> Result<PathBuf> {
    let abs = std::path::absolute(path)?;
    let mut existing = abs.as_path();
    let mut suffix = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            break;
        };
        suffix.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            break;
        };
        existing = parent;
    }
    let mut resolved = existing
        .canonicalize()
        .unwrap_or_else(|_| existing.to_path_buf());
    for part in suffix.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

/// Reject filesystem root, user home, symlinked roots, and native provider directories
/// (including symlinked native provider directories such as `~/.claude -> ~/dotfiles/claude`).
/// Fails closed if `home` cannot be canonicalized.
pub fn reject_protected_data_dir(data_dir: &Path, home: &Path) -> Result<()> {
    let home_canon = home
        .canonicalize()
        .context("User home directory could not be canonicalized.")?;
    let abs_data = std::path::absolute(data_dir)?;

    if let Ok(meta) = fs::symlink_metadata(&abs_data) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_dir(),
            "Refusing Trogdor data directory {}: must be a real directory, not a symbolic link.",
            abs_data.display()
        );
    }
    profiles::reject_symlink_ancestors(&abs_data, "Trogdor data directory")?;

    let resolved = resolve_existing_prefix(&abs_data)?;
    ensure!(
        resolved.parent().is_some(),
        "Refusing to use filesystem root as a Trogdor data directory."
    );
    ensure!(
        resolved != home_canon,
        "Refusing to use user home directory as a Trogdor data directory."
    );

    for protected in PROTECTED_HOME_DIRS {
        let native_lex = home_canon.join(protected);
        ensure!(
            resolved != native_lex && !resolved.starts_with(&native_lex),
            "Refusing to use native provider directory {} as a Trogdor data directory.",
            native_lex.display()
        );
        if let Ok(native_canon) = native_lex.canonicalize() {
            ensure!(
                resolved != native_canon && !resolved.starts_with(&native_canon),
                "Refusing to use native provider directory {} (canonical {}) as a Trogdor data directory.",
                native_lex.display(),
                native_canon.display()
            );
        }
    }
    Ok(())
}

/// Read persisted setup state from `store.root/setup-state.json`.
/// Rejects symlinks (file or ancestor) and caps reads at 16 KiB. Returns `Ok(None)` when absent.
pub fn read_setup_state(store: &Store) -> Result<Option<SetupState>> {
    read_setup_state_at_data_dir(&store.root)
}

/// Non-creating variant of `read_setup_state` for a raw `data_dir` path.
pub fn read_setup_state_at_data_dir(data_dir: &Path) -> Result<Option<SetupState>> {
    let path = setup_state_path_at_data_dir(data_dir);
    profiles::reject_symlink_ancestors(&path, SETUP_STATE_FILE)?;
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(meta) => {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "{SETUP_STATE_FILE} must be a regular file, not a symbolic link."
            );
        }
    }
    let bytes = profiles::read_bounded(&path, MAX_SETUP_STATE_BYTES)?;
    let state: SetupState =
        serde_json::from_slice(&bytes).context("setup-state.json is malformed.")?;
    ensure!(
        state.schema_version == SETUP_STATE_SCHEMA_VERSION,
        "Unsupported setup-state.json schema version."
    );
    Ok(Some(state))
}

fn atomic_write_setup_state(store: &Store, state: &SetupState) -> Result<()> {
    store.require_live()?;
    profiles::private_dir(&store.root)?;
    let dst = setup_state_path(store);
    profiles::reject_symlink_ancestors(&dst, SETUP_STATE_FILE)?;
    if let Ok(meta) = fs::symlink_metadata(&dst) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "{SETUP_STATE_FILE} must be a regular file, not a symbolic link."
        );
    }
    let mut bytes = serde_json::to_vec_pretty(state)?;
    bytes.push(b'\n');
    ensure!(
        bytes.len() <= MAX_SETUP_STATE_BYTES,
        "{SETUP_STATE_FILE} exceeds size limit."
    );
    let tmp = store.root.join(format!(
        ".setup-state.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    profiles::write_private_new(&tmp, &bytes)?;
    if let Ok(meta) = fs::symlink_metadata(&dst)
        && (profiles::is_link(&meta) || !meta.is_file())
    {
        let _ = fs::remove_file(&tmp);
        bail!("{SETUP_STATE_FILE} must be a regular file, not a symbolic link.");
    }
    if let Err(e) = fs::rename(&tmp, &dst) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Atomically persist setup completion. Refuses demonstration stores and symlinks.
pub fn mark_completed(
    store: &Store,
    last_step: usize,
    shims_configured: bool,
    maestro_configured: bool,
) -> Result<SetupState> {
    store.require_live()?;
    let state = SetupState {
        schema_version: SETUP_STATE_SCHEMA_VERSION,
        completed_at_ms: Some(crate::now_ms()),
        skipped_at_ms: None,
        last_step,
        shims_configured,
        maestro_configured,
    };
    atomic_write_setup_state(store, &state)?;
    Ok(state)
}

/// Atomically persist setup skip. Refuses demonstration stores and symlinks.
pub fn mark_skipped(store: &Store, last_step: usize) -> Result<SetupState> {
    store.require_live()?;
    let state = SetupState {
        schema_version: SETUP_STATE_SCHEMA_VERSION,
        completed_at_ms: None,
        skipped_at_ms: Some(crate::now_ms()),
        last_step,
        shims_configured: false,
        maestro_configured: false,
    };
    atomic_write_setup_state(store, &state)?;
    Ok(state)
}

fn remove_setup_state_file_at_data_dir(data_dir: &Path) -> Result<bool> {
    let path = setup_state_path_at_data_dir(data_dir);
    profiles::reject_symlink_ancestors(&path, SETUP_STATE_FILE)?;
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
        Ok(meta) => {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "{SETUP_STATE_FILE} must be a regular file, not a symbolic link."
            );
            fs::remove_file(&path)?;
            Ok(true)
        }
    }
}

/// Remove `setup-state.json` safely, rejecting symlinks and demonstration stores.
pub fn reset_setup_state(store: &Store) -> Result<()> {
    store.require_live()?;
    let _ = remove_setup_state_file_at_data_dir(&store.root)?;
    Ok(())
}

fn open_existing_sqlite_readonly(data_dir: &Path) -> Result<Option<Connection>> {
    let db_path = data_dir.join("state.sqlite3");
    match fs::symlink_metadata(&db_path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(meta) => {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "Unsafe link in Trogdor storage."
            );
        }
    }
    profiles::reject_symlink_ancestors(&db_path, "Trogdor database")?;
    for suffix in ["-wal", "-shm"] {
        let sidecar = data_dir.join(format!("state.sqlite3{suffix}"));
        if let Ok(meta) = fs::symlink_metadata(&sidecar) {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "Unsafe link in Trogdor storage."
            );
        }
    }
    let conn = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(750))?;
    conn.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    Ok(Some(conn))
}

fn is_demo_at_data_dir(data_dir: &Path) -> Result<bool> {
    let Some(conn) = open_existing_sqlite_readonly(data_dir)? else {
        return Ok(false);
    };
    let has_metadata: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='metadata')",
        [],
        |r| r.get(0),
    )?;
    if !has_metadata {
        return Ok(false);
    }
    let demo: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM metadata WHERE name='demo' AND value='true')",
        [],
        |r| r.get(0),
    )?;
    Ok(demo)
}

/// Returns `true` ONLY when `!is_demo && !is_capture` (and the store itself is live)
/// AND `read_setup_state(store)` is `Ok(None)` or both `completed_at_ms` and `skipped_at_ms` are `None`.
pub fn should_auto_launch_wizard(store: &Store, is_demo: bool, is_capture: bool) -> bool {
    if is_demo || is_capture {
        return false;
    }
    if store.is_demo().unwrap_or(true) {
        return false;
    }
    match read_setup_state(store) {
        Ok(None) => true,
        Ok(Some(state)) => state.completed_at_ms.is_none() && state.skipped_at_ms.is_none(),
        Err(_) => false,
    }
}

/// Non-creating variant of `should_auto_launch_wizard` for a raw `data_dir` path.
pub fn should_auto_launch_wizard_at_data_dir(
    data_dir: &Path,
    is_demo: bool,
    is_capture: bool,
) -> bool {
    if is_demo || is_capture {
        return false;
    }
    if is_demo_at_data_dir(data_dir).unwrap_or(true) {
        return false;
    }
    match read_setup_state_at_data_dir(data_dir) {
        Ok(None) => true,
        Ok(Some(state)) => state.completed_at_ms.is_none() && state.skipped_at_ms.is_none(),
        Err(_) => false,
    }
}

fn resolve_system_home() -> Option<PathBuf> {
    shim::os_home_dir()
        .or_else(|| directories_next::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf()))
}

fn crew_detected_in_home(home: &Path, path_env: Option<&OsStr>) -> bool {
    let config = home.join(".config/crew");
    let locations = crew::Locations::new(home.to_path_buf(), config);
    locations.ledgers.iter().any(|p| p.exists())
        || locations.config.join("registry.json").exists()
        || home
            .join("Applications/Crew.app/Contents/Info.plist")
            .is_file()
        || home
            .join(".config/crew/active-accounts/state.json")
            .exists()
        || path_env.is_some_and(|paths| {
            std::env::split_paths(paths).any(|p| {
                p.is_absolute()
                    && p.join(if cfg!(windows) { "crew.exe" } else { "crew" })
                        .is_file()
            })
        })
}

fn harnesses_from_status(shim_status: Option<&shim::ShimSystemStatus>) -> Vec<HarnessScanItem> {
    match shim_status {
        Some(status) => status
            .tools
            .iter()
            .map(|t| HarnessScanItem {
                tool: t.tool,
                display_name: t.tool.display_name().to_string(),
                binary_name: t.tool.binary_name().to_string(),
                detected_path: t.real_binary.clone(),
                state: t.path_state.clone(),
                active_default: t.default.as_ref().map(|d| d.label.clone()),
            })
            .collect(),
        None => shim::ShimTool::ALL
            .into_iter()
            .map(|tool| HarnessScanItem {
                tool,
                display_name: tool.display_name().to_string(),
                binary_name: tool.binary_name().to_string(),
                detected_path: None,
                state: shim::PathResolutionState::NotInstalled,
                active_default: None,
            })
            .collect(),
    }
}

fn shell_reload_hint_for(
    home: Option<&Path>,
    shim_status: Option<&shim::ShimSystemStatus>,
) -> String {
    if cfg!(windows) {
        return "Windows uses native per-launch profile isolation; no shell reload is required."
            .to_string();
    }
    if let Some(status) = shim_status {
        return status.reload_snippet.clone();
    }
    if let Some(home) = home {
        return shim::shell_reload_snippet_for_home(home);
    }
    shim::shell_reload_snippet()
}

/// Inspect the live host environment (harnesses, shims, Crew, Maestro, discovery) without mutating anything.
pub fn scan_environment(store: &Store) -> EnvironmentScan {
    scan_environment_at_data_dir(&store.root)
}

/// Non-creating environment scan for a raw `data_dir` path.
pub fn scan_environment_at_data_dir(data_dir: &Path) -> EnvironmentScan {
    let home_dir = resolve_system_home();
    let path_env = std::env::var_os("PATH");
    let discovery = discovery::scan_default().unwrap_or_default();
    let crew_detected = crew::Locations::system()
        .map(|loc| loc.detected())
        .unwrap_or(false);
    let shim_status = home_dir
        .as_deref()
        .map(|home| shim::inspect_status(data_dir, home, path_env.as_deref()));
    let maestro_status = home_dir.as_deref().and_then(|home| {
        let maestro_dir = maestro::default_maestro_dir(home);
        maestro::detect_maestro_shim_status(home, &maestro_dir).ok()
    });
    let maestro_detected = maestro_status
        .as_ref()
        .is_some_and(|m| m.connection != maestro::MaestroConnection::NotInstalled);
    let maestro_shims_enabled = maestro_status
        .as_ref()
        .is_some_and(|m| m.connection == maestro::MaestroConnection::Connected);
    let harnesses = harnesses_from_status(shim_status.as_ref());
    let shell_reload_hint = shell_reload_hint_for(home_dir.as_deref(), shim_status.as_ref());

    EnvironmentScan {
        posix_shims_supported: cfg!(unix),
        home_dir,
        crew_detected,
        maestro_detected,
        maestro_shims_enabled,
        shim_status,
        maestro_status,
        harnesses,
        shell_reload_hint,
        discovery,
    }
}

/// Testable environment scan scoped to an explicit `home` directory and `PATH`.
pub fn scan_environment_with_home(
    store: &Store,
    home: &Path,
    path_env: Option<&OsStr>,
) -> EnvironmentScan {
    scan_environment_at_data_dir_with_home(&store.root, home, path_env)
}

/// Non-creating environment scan scoped to explicit `data_dir`, `home`, and `PATH`.
pub fn scan_environment_at_data_dir_with_home(
    data_dir: &Path,
    home: &Path,
    path_env: Option<&OsStr>,
) -> EnvironmentScan {
    let discovery = discovery::scan(home, &home.join(".config/crew")).unwrap_or_default();
    let crew_detected = crew_detected_in_home(home, path_env);
    let shim_status = Some(shim::inspect_status(data_dir, home, path_env));
    let maestro_dir = maestro::default_maestro_dir(home);
    let maestro_status = maestro::detect_maestro_shim_status(home, &maestro_dir).ok();
    let maestro_detected = maestro_status
        .as_ref()
        .is_some_and(|m| m.connection != maestro::MaestroConnection::NotInstalled);
    let maestro_shims_enabled = maestro_status
        .as_ref()
        .is_some_and(|m| m.connection == maestro::MaestroConnection::Connected);
    let harnesses = harnesses_from_status(shim_status.as_ref());
    let shell_reload_hint = shell_reload_hint_for(Some(home), shim_status.as_ref());

    EnvironmentScan {
        posix_shims_supported: cfg!(unix),
        home_dir: Some(home.to_path_buf()),
        crew_detected,
        maestro_detected,
        maestro_shims_enabled,
        shim_status,
        maestro_status,
        harnesses,
        shell_reload_hint,
        discovery,
    }
}

fn same_canonical_or_lexical(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

/// Guided setup action: optionally install POSIX PATH shims (with PATH repair when needed)
/// and/or wire Maestro provider configs to Trogdor shims.
pub fn apply_harness_setup(
    store: &Store,
    install_shims: bool,
    enable_maestro: bool,
) -> Result<HarnessSetupOutcome> {
    store.require_live()?;
    if cfg!(windows) {
        if install_shims || enable_maestro {
            bail!(
                "POSIX PATH shims are not used on Windows. Trogdor isolates each Windows CLI launch natively per process."
            );
        }
        return Ok(HarnessSetupOutcome {
            shims_installed: false,
            path_repaired: false,
            maestro_enabled: false,
            summary:
                "Windows uses native per-launch profile isolation; no POSIX shims were modified."
                    .to_string(),
            shell_reload_hint: None,
            warnings: Vec::new(),
        });
    }
    let home = resolve_system_home().context("Could not locate user home directory.")?;
    apply_harness_setup_with_home(store, &home, None, install_shims, enable_maestro)
}

/// Testable variant of `apply_harness_setup` scoped to an explicit `home` and optional `trogdor_bin`.
pub fn apply_harness_setup_with_home(
    store: &Store,
    home: &Path,
    trogdor_bin: Option<&Path>,
    install_shims: bool,
    enable_maestro: bool,
) -> Result<HarnessSetupOutcome> {
    store.require_live()?;
    if cfg!(windows) {
        if install_shims || enable_maestro {
            bail!(
                "POSIX PATH shims are not used on Windows. Trogdor isolates each Windows CLI launch natively per process."
            );
        }
        return Ok(HarnessSetupOutcome {
            shims_installed: false,
            path_repaired: false,
            maestro_enabled: false,
            summary:
                "Windows uses native per-launch profile isolation; no POSIX shims were modified."
                    .to_string(),
            shell_reload_hint: None,
            warnings: Vec::new(),
        });
    }

    let mut shims_installed = false;
    let mut path_repaired = false;
    let mut maestro_enabled = false;
    let mut warnings = Vec::new();
    let mut shell_reload_hint = None;

    if install_shims {
        let bin = match trogdor_bin {
            Some(path) => path.to_path_buf(),
            None => service::cli_binary()?,
        };
        let default_data_dir = maestro::trogdor_data_dir(home);
        let custom_data_dir = if same_canonical_or_lexical(&store.root, &default_data_dir) {
            None
        } else {
            Some(store.root.as_path())
        };
        let rcs = shim::default_rc_targets(home);
        let report = shim::install_shims(home, &bin, custom_data_dir, &rcs)?;
        shims_installed = true;
        for skipped in &report.rc_skipped_symlinks {
            warnings.push(format!(
                "Skipped symlinked shell profile {} — add manually: {}",
                skipped.display(),
                report.path_snippet
            ));
        }

        let rc_status = shim::inspect_status(&store.root, home, None);
        let has_writable_rc = !rcs.is_empty() && report.rc_skipped_symlinks.len() < rcs.len();
        if rc_status.master == shim::MasterShimState::NeedsPath && has_writable_rc {
            let repair = shim::repair_shim_path(home, &bin, custom_data_dir, &rcs)?;
            path_repaired = !repair.rc_updated.is_empty();
            for skipped in &repair.rc_skipped_symlinks {
                let msg = format!(
                    "Skipped symlinked shell profile {} — add manually: {}",
                    skipped.display(),
                    repair.path_snippet
                );
                if !warnings.contains(&msg) {
                    warnings.push(msg);
                }
            }
        }
        shell_reload_hint = Some(shim::shell_reload_snippet_for_home(home));
    }

    if enable_maestro {
        let maestro_dir = maestro::default_maestro_dir(home);
        let current = maestro::detect_maestro_shim_status(home, &maestro_dir)?;
        if current.connection == maestro::MaestroConnection::NotInstalled {
            warnings.push(format!(
                "Maestro was not detected at {}; skipped Maestro provider wiring.",
                maestro_dir.display()
            ));
        } else {
            let enabled = maestro::enable_maestro_shims(home, &maestro_dir)?;
            maestro_enabled = enabled.connection == maestro::MaestroConnection::Connected;
        }
    }

    let summary = match (shims_installed, path_repaired, maestro_enabled) {
        (true, true, true) => {
            "Installed CLI shims, repaired shell PATH precedence, and connected Maestro providers."
                .to_string()
        }
        (true, false, true) => "Installed CLI shims and connected Maestro providers.".to_string(),
        (true, true, false) => {
            "Installed CLI shims and repaired shell PATH precedence.".to_string()
        }
        (true, false, false) => "Installed CLI shims and updated shell profile PATH.".to_string(),
        (false, _, true) => "Connected Maestro providers to Trogdor shims.".to_string(),
        (false, _, false) => "No harness changes were applied.".to_string(),
    };

    Ok(HarnessSetupOutcome {
        shims_installed,
        path_repaired,
        maestro_enabled,
        summary,
        shell_reload_hint,
        warnings,
    })
}

pub fn manual_app_removal_hint() -> String {
    #[cfg(target_os = "macos")]
    {
        "To finish removing Trogdor on macOS: move Trogdor.app to Trash and remove ~/.local/bin/trogdor if present."
            .to_string()
    }
    #[cfg(target_os = "linux")]
    {
        "To finish removing Trogdor on Linux: run ~/.local/share/trogdor/uninstall.sh (or remove ~/.local/bin/trogdor-desktop, ~/.local/bin/trogdor, and ~/.local/share/applications/dev.trogdor.Trogdor.desktop)."
            .to_string()
    }
    #[cfg(windows)]
    {
        "To finish removing Trogdor on Windows: uninstall Trogdor from Settings -> Apps -> Installed Apps, or run uninstall.ps1."
            .to_string()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        "Remove the Trogdor binary from your PATH to finish uninstalling.".to_string()
    }
}

fn preserves_note() -> String {
    "Native provider profiles and credentials (~/.claude, ~/.codex, ~/.gemini, ~/.grok, ~/.antigravity) and running AI CLI processes are always preserved."
        .to_string()
}

fn uninstall_rc_targets(home: &Path) -> Vec<PathBuf> {
    let mut targets = shim::default_rc_targets(home);
    for extra in [".zshrc", ".zprofile", ".bashrc", ".bash_profile"] {
        let candidate = home.join(extra);
        if fs::symlink_metadata(&candidate).is_ok() && !targets.contains(&candidate) {
            targets.push(candidate);
        }
    }
    targets
}

fn rc_targets_have_trogdor_block(rc_targets: &[PathBuf]) -> bool {
    rc_targets.iter().any(|rc| {
        fs::symlink_metadata(rc).is_ok_and(|m| !profiles::is_link(&m) && m.is_file())
            && profiles::read_bounded(rc, shim::MAX_RC_BYTES)
                .ok()
                .and_then(|raw| String::from_utf8(raw).ok())
                .is_some_and(|text| text.contains(shim::RC_MARKER_START))
    })
}

fn data_dir_has_owned_data(data_dir: &Path) -> bool {
    OWNED_STORE_FILES
        .iter()
        .any(|name| fs::symlink_metadata(data_dir.join(name)).is_ok())
        || OWNED_STORE_DIRS
            .iter()
            .any(|name| fs::symlink_metadata(data_dir.join(name)).is_ok())
}

fn open_lock_file_nofollow(path: &Path) -> Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    ensure!(
        !profiles::is_link(&meta) && meta.is_file(),
        "Lock file {} must be a regular file.",
        path.display()
    );
    Ok(file)
}

fn is_lock_contended(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
        Ok(meta) => {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "Lock file {} must be a regular file.",
                path.display()
            );
        }
    }
    let file = open_lock_file_nofollow(path)?;
    match file.try_lock_exclusive() {
        Ok(()) => Ok(false),
        Err(err) if err.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(true),
        Err(err) => Err(err.into()),
    }
}

fn monitor_appears_active_at_data_dir(data_dir: &Path) -> bool {
    let now = crate::now_ms();
    if let Ok(Some(conn)) = open_existing_sqlite_readonly(data_dir)
        && let Ok(Some(seen)) = conn
            .query_row("SELECT seen FROM service WHERE id=1", [], |r| {
                r.get::<_, Option<i64>>(0)
            })
            .optional()
            .map(Option::flatten)
        && seen > 0
        && seen <= now.saturating_add(5000)
        && now.saturating_sub(seen) < 10_000
    {
        return true;
    }
    is_lock_contended(&data_dir.join("monitor.lock")).unwrap_or(false)
}

/// Build a read-only preview of every revert step `execute_uninstall` would perform.
pub fn plan_uninstall(store: &Store, opts: UninstallOptions) -> UninstallPlan {
    plan_uninstall_at_data_dir(&store.root, opts)
}

/// Non-creating read-only preview of `execute_uninstall_at_data_dir`.
pub fn plan_uninstall_at_data_dir(data_dir: &Path, opts: UninstallOptions) -> UninstallPlan {
    match resolve_system_home() {
        Some(home) => plan_uninstall_at_data_dir_with_home(data_dir, opts, &home),
        None => UninstallPlan {
            steps: vec![UninstallStep {
                id: "home_unavailable".to_string(),
                label: "Locate home directory".to_string(),
                detail: "Could not locate user home directory; shell shims and Maestro could not be inspected."
                    .to_string(),
                will_modify: false,
            }],
            preserves_note: preserves_note(),
            manual_app_removal_hint: manual_app_removal_hint(),
        },
    }
}

/// Testable read-only preview of `execute_uninstall_with_home`.
pub fn plan_uninstall_with_home(
    store: &Store,
    opts: UninstallOptions,
    home: &Path,
) -> UninstallPlan {
    plan_uninstall_at_data_dir_with_home(&store.root, opts, home)
}

/// Non-creating read-only preview scoped to explicit `data_dir` and `home`.
pub fn plan_uninstall_at_data_dir_with_home(
    data_dir: &Path,
    opts: UninstallOptions,
    home: &Path,
) -> UninstallPlan {
    let mut steps = Vec::new();

    // 1. Stop background monitor
    let monitor_running = monitor_appears_active_at_data_dir(data_dir);
    steps.push(UninstallStep {
        id: "stop_monitor".to_string(),
        label: "Stop background monitor".to_string(),
        detail: if !opts.stop_monitor {
            "Skipped (stop_monitor is disabled). Running provider CLIs are never killed."
                .to_string()
        } else if monitor_running {
            "Stop the Trogdor background monitor. Running AI CLI processes continue untouched."
                .to_string()
        } else {
            "Background monitor is not running.".to_string()
        },
        will_modify: opts.stop_monitor && monitor_running,
    });

    // 2. Revert Maestro shims
    let maestro_dir = maestro::default_maestro_dir(home);
    let (maestro_will_modify, maestro_detail) =
        match maestro::detect_maestro_shim_status(home, &maestro_dir) {
            Ok(status) => match status.connection {
                maestro::MaestroConnection::Connected | maestro::MaestroConnection::Partial => (
                    true,
                    format!(
                        "Restore prior Maestro provider customPath settings in {}.",
                        status.config_path.display()
                    ),
                ),
                maestro::MaestroConnection::Disconnected => (
                    false,
                    "Maestro is installed, but no provider paths point at Trogdor shims."
                        .to_string(),
                ),
                maestro::MaestroConnection::NotInstalled => {
                    (false, "Maestro is not installed.".to_string())
                }
            },
            Err(err) => (
                false,
                format!("Could not inspect Maestro config safely ({err})."),
            ),
        };
    steps.push(UninstallStep {
        id: "revert_maestro".to_string(),
        label: "Revert Maestro provider shims".to_string(),
        detail: maestro_detail,
        will_modify: maestro_will_modify,
    });

    // 3. Uninstall shims + strip RC block
    let shim_status = shim::inspect_status(data_dir, home, None);
    let installed_shim_count = shim_status
        .tools
        .iter()
        .filter(|t| t.shim_installed)
        .count();
    let rc_targets = uninstall_rc_targets(home);
    let has_rc_block = rc_targets_have_trogdor_block(&rc_targets);
    let shims_will_modify = installed_shim_count > 0 || has_rc_block;
    steps.push(UninstallStep {
        id: "uninstall_shims".to_string(),
        label: "Remove PATH shims and shell profile block".to_string(),
        detail: if shims_will_modify {
            format!(
                "Remove {installed_shim_count} Trogdor shim(s) from {} and strip '{}' blocks while preserving unrelated shell RC lines.",
                shim::shims_dir(home).display(),
                shim::RC_MARKER_START
            )
        } else {
            "No Trogdor PATH shims or shell RC blocks found.".to_string()
        },
        will_modify: shims_will_modify,
    });

    // 3b. Purge active-defaults.json if requested (or when purged as part of purge_data)
    let defaults_path = shim::defaults_path(data_dir);
    let defaults_exists = fs::symlink_metadata(&defaults_path).is_ok();
    let (defaults_will_modify, defaults_detail) = if opts.purge_defaults {
        if defaults_exists {
            (
                true,
                format!(
                    "Clear all saved tool defaults in {}.",
                    defaults_path.display()
                ),
            )
        } else {
            (false, "No active-defaults.json file present.".to_string())
        }
    } else if opts.purge_data {
        if defaults_exists {
            (
                true,
                format!(
                    "Removed as part of purging Trogdor data ({}).",
                    defaults_path.display()
                ),
            )
        } else {
            (false, "No active-defaults.json file present.".to_string())
        }
    } else {
        (
            false,
            "Preserved unless default accounts are cleared.".to_string(),
        )
    };
    steps.push(UninstallStep {
        id: "purge_defaults".to_string(),
        label: "Clear saved system defaults".to_string(),
        detail: defaults_detail,
        will_modify: defaults_will_modify,
    });

    // 4a. Clear setup-state.json
    let state_path = setup_state_path_at_data_dir(data_dir);
    let setup_state_exists = fs::symlink_metadata(&state_path).is_ok();
    steps.push(UninstallStep {
        id: "clear_setup_state".to_string(),
        label: "Clear setup wizard state".to_string(),
        detail: if setup_state_exists {
            format!("Remove {}.", state_path.display())
        } else {
            "setup-state.json is not present.".to_string()
        },
        will_modify: setup_state_exists,
    });

    // 4b. Purge Trogdor-owned store data if requested
    let owned_data_exists = data_dir_has_owned_data(data_dir);
    steps.push(UninstallStep {
        id: "purge_data".to_string(),
        label: "Purge Trogdor data directory".to_string(),
        detail: if !opts.purge_data {
            format!("Preserved Trogdor state under {}.", data_dir.display())
        } else if owned_data_exists {
            format!(
                "Remove Trogdor-owned state files and managed profiles inside {}. Native provider homes are never touched.",
                data_dir.display()
            )
        } else {
            "No Trogdor-owned state files present to purge.".to_string()
        },
        will_modify: opts.purge_data && owned_data_exists,
    });

    UninstallPlan {
        steps,
        preserves_note: preserves_note(),
        manual_app_removal_hint: manual_app_removal_hint(),
    }
}

/// Execute clean-revert uninstall in strict order:
///
/// 1. Stop background monitor (if `opts.stop_monitor`).
/// 2. Revert Maestro provider shims.
/// 3. Uninstall shims and shell RC block (plus clear defaults if `opts.purge_defaults`).
/// 4. Clear `setup-state.json` (plus purge Trogdor-owned state files in `store.root` if `opts.purge_data`).
pub fn execute_uninstall(store: &Store, opts: UninstallOptions) -> Result<UninstallOutcome> {
    let home = resolve_system_home().context("Could not locate user home directory.")?;
    execute_uninstall_with_home(store, opts, &home)
}

/// Non-creating variant of `execute_uninstall` for a raw `data_dir` path.
pub fn execute_uninstall_at_data_dir(
    data_dir: &Path,
    opts: UninstallOptions,
) -> Result<UninstallOutcome> {
    let home = resolve_system_home().context("Could not locate user home directory.")?;
    execute_uninstall_at_data_dir_with_home(data_dir, opts, &home)
}

/// Testable variant of `execute_uninstall` scoped to an explicit `home` directory.
pub fn execute_uninstall_with_home(
    store: &Store,
    opts: UninstallOptions,
    home: &Path,
) -> Result<UninstallOutcome> {
    execute_uninstall_at_data_dir_with_home(&store.root, opts, home)
}

/// Non-creating uninstall execution scoped to explicit `data_dir` and `home`.
/// Never creates `state.sqlite3`; opens `Store` only when `state.sqlite3` already exists.
pub fn execute_uninstall_at_data_dir_with_home(
    data_dir: &Path,
    opts: UninstallOptions,
    home: &Path,
) -> Result<UninstallOutcome> {
    execute_uninstall_at_data_dir_with_home_inner(data_dir, opts, home, false)
}

fn execute_uninstall_at_data_dir_with_home_inner(
    data_dir: &Path,
    opts: UninstallOptions,
    home: &Path,
    allow_active_desktop: bool,
) -> Result<UninstallOutcome> {
    reject_protected_data_dir(data_dir, home)?;

    if opts.dry_run {
        let plan = plan_uninstall_at_data_dir_with_home(data_dir, opts, home);
        let reverted = plan
            .steps
            .iter()
            .filter(|s| s.will_modify)
            .map(|s| format!("[dry-run] {}: {}", s.label, s.detail))
            .collect();
        let skipped = plan
            .steps
            .iter()
            .filter(|s| !s.will_modify)
            .map(|s| format!("{}: {}", s.label, s.detail))
            .collect();
        let shell_reload_hint = if !cfg!(windows)
            && plan
                .steps
                .iter()
                .any(|s| s.id == "uninstall_shims" && s.will_modify)
        {
            Some(shim::shell_reload_snippet_for_home(home))
        } else {
            None
        };
        return Ok(UninstallOutcome {
            dry_run: true,
            reverted,
            skipped,
            warnings: Vec::new(),
            shell_reload_hint,
            manual_app_removal_hint: plan.manual_app_removal_hint,
        });
    }

    ensure!(
        !is_demo_at_data_dir(data_dir)?,
        "This is a demonstration store. Use a separate data directory for real accounts."
    );

    // Pre-flight validation (F-25): verify owned store targets, symlinks, desktop.lock, and
    // (when stop_monitor is false or monitor lock is held without a state DB) monitor.lock
    // BEFORE Steps 1–4 mutate Maestro config, ~/.trogdor/shims, shell RC files, or setup-state.json.
    if opts.purge_data {
        validate_purge_owned_store_preflight(
            data_dir,
            home,
            allow_active_desktop,
            !opts.stop_monitor,
        )?;
    }
    if opts.stop_monitor && monitor_appears_active_at_data_dir(data_dir) {
        let db_path = data_dir.join("state.sqlite3");
        match fs::symlink_metadata(&db_path) {
            Ok(meta) => {
                ensure!(
                    !profiles::is_link(&meta) && meta.is_file(),
                    "Unsafe link in Trogdor storage."
                );
            }
            Err(_) => {
                bail!(
                    "Background monitor lock is held without a state database; stop the monitor before uninstalling."
                );
            }
        }
    }

    let mut reverted = Vec::new();
    let mut skipped = Vec::new();
    let mut warnings = Vec::new();
    let mut shell_reload_hint = None;

    // Step 1: Stop background monitor (never kills running provider CLIs).
    if opts.stop_monitor {
        if monitor_appears_active_at_data_dir(data_dir) {
            let store = Store::open(data_dir)?;
            store.require_live()?;
            service::stop(&store)?;
            reverted.push(
                "Stopped Trogdor background monitor (running CLI processes unaffected)."
                    .to_string(),
            );
        } else {
            skipped.push("Background monitor was not running.".to_string());
        }
    } else {
        skipped.push("Skipped stopping background monitor (stop_monitor=false).".to_string());
    }

    // Confirm monitor.lock is now completely free before Steps 2–4 mutate host config.
    if opts.purge_data {
        validate_purge_owned_store_preflight(data_dir, home, allow_active_desktop, true)?;
    }

    // Step 2: Revert Maestro shims BEFORE removing ~/.trogdor/shims so Maestro is never left
    // pointing at deleted shim paths.
    let maestro_dir = maestro::default_maestro_dir(home);
    match maestro::detect_maestro_shim_status(home, &maestro_dir) {
        Ok(status) => match status.connection {
            maestro::MaestroConnection::Connected | maestro::MaestroConnection::Partial => {
                maestro::disable_maestro_shims(home, &maestro_dir)?;
                reverted.push(format!(
                    "Reverted Maestro provider customPath overrides in {}.",
                    status.config_path.display()
                ));
            }
            maestro::MaestroConnection::Disconnected => {
                skipped.push("Maestro had no Trogdor shim overrides.".to_string());
            }
            maestro::MaestroConnection::NotInstalled => {
                skipped.push("Maestro is not installed.".to_string());
            }
        },
        Err(err) => {
            warnings.push(format!(
                "Could not inspect Maestro config safely ({err}); check Maestro provider customPath manually."
            ));
            skipped.push("Skipped Maestro revert due to unreadable config.".to_string());
        }
    }

    // Step 3: Remove ~/.trogdor/shims + strip shell RC blocks; optionally clear active-defaults.json.
    let rc_targets = uninstall_rc_targets(home);
    let shim_report = shim::uninstall_shims(home, &rc_targets)?;
    if !shim_report.shims_removed.is_empty() {
        reverted.push(format!(
            "Removed {} Trogdor shim(s) from {}.",
            shim_report.shims_removed.len(),
            shim::shims_dir(home).display()
        ));
    }
    for rc in &shim_report.rc_updated {
        reverted.push(format!("Removed Trogdor PATH block from {}.", rc.display()));
    }
    if !shim_report.rc_updated.is_empty() && !cfg!(windows) {
        shell_reload_hint = Some(shim::shell_reload_snippet_for_home(home));
    }
    if shim_report.shims_removed.is_empty() && shim_report.rc_updated.is_empty() {
        skipped.push("No Trogdor PATH shims or shell RC blocks found.".to_string());
    }
    for skipped_link in &shim_report.rc_skipped_symlinks {
        warnings.push(format!(
            "Skipped symlinked shell profile {} — remove any '{}' block manually.",
            skipped_link.display(),
            shim::RC_MARKER_START
        ));
    }

    let defaults_file = shim::defaults_path(data_dir);
    let defaults_exists = fs::symlink_metadata(&defaults_file).is_ok();
    if opts.purge_defaults {
        if defaults_exists {
            shim::clear_default(data_dir, None, crate::now_ms())?;
            reverted.push(format!(
                "Cleared saved system defaults in {}.",
                defaults_file.display()
            ));
        } else {
            skipped.push("No saved active-defaults.json to clear.".to_string());
        }
    } else if opts.purge_data {
        if defaults_exists {
            reverted.push(format!(
                "Removing saved system defaults ({}) as part of Trogdor data purge.",
                defaults_file.display()
            ));
        } else {
            skipped.push("No saved active-defaults.json present.".to_string());
        }
    } else {
        skipped.push("Preserved saved system defaults (purge_defaults=false).".to_string());
    }

    // Step 4: Clear setup-state.json; only purge Trogdor-owned state inside data_dir when requested.
    let state_file = setup_state_path_at_data_dir(data_dir);
    if remove_setup_state_file_at_data_dir(data_dir)? {
        reverted.push(format!("Removed {}.", state_file.display()));
    } else {
        skipped.push("setup-state.json was not present.".to_string());
    }

    if opts.purge_data {
        profiles::cleanup_isolated_keychain_passphrases_under(data_dir);
        let removed_count = purge_owned_store_data_at_dir(data_dir, home, allow_active_desktop)?;
        if removed_count > 0 {
            reverted.push(format!(
                "Purged {removed_count} Trogdor-owned state item(s) inside {}.",
                data_dir.display()
            ));
        } else {
            skipped.push("No Trogdor-owned state files remained to purge.".to_string());
        }
    } else {
        skipped.push("Preserved Trogdor data store (purge_data=false).".to_string());
    }

    Ok(UninstallOutcome {
        dry_run: false,
        reverted,
        skipped,
        warnings,
        shell_reload_hint,
        manual_app_removal_hint: manual_app_removal_hint(),
    })
}

/// Compute the macOS Keychain service name (`Claude Code-credentials-<sha8>`) for a non-native
/// extra Claude profile directory (e.g. `~/.claude-fyc`). Strictly returns `None` for native
/// `~/.claude` or any non-`.claude-*` path so the user's primary native login is never touched.
pub fn claude_keychain_service_for_extra_profile(dir: &Path, home: &Path) -> Option<String> {
    let name = dir.file_name()?.to_str()?;
    if !name.starts_with(".claude-") || name == ".claude" {
        return None;
    }
    let home_canon = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    let native_claude = home_canon.join(".claude");
    let resolved = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    if resolved == native_claude || resolved == home_canon {
        return None;
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, resolved.to_string_lossy().as_bytes());
    let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    Some(format!("Claude Code-credentials-{}", &hex[..8]))
}

fn path_is_within_candidate(active_path: &Path, candidate_canon: &Path) -> bool {
    let resolved = active_path
        .canonicalize()
        .unwrap_or_else(|_| active_path.to_path_buf());
    resolved == candidate_canon || resolved.starts_with(candidate_canon)
}

fn is_active_runtime_home(candidate: &Path) -> bool {
    let cand = candidate
        .canonicalize()
        .unwrap_or_else(|_| candidate.to_path_buf());
    for var in [
        "HOME",
        "USERPROFILE",
        "AGY_CONFIG_DIR",
        "ANTIGRAVITY_APP_DATA_DIR",
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "CREW_HOME",
        "TROGDOR_MANAGED_HOME",
    ] {
        if let Some(raw) = std::env::var_os(var)
            && !raw.is_empty()
            && path_is_within_candidate(Path::new(&raw), &cand)
        {
            return true;
        }
    }
    if let Ok(cwd) = std::env::current_dir()
        && path_is_within_candidate(&cwd, &cand)
    {
        return true;
    }
    false
}

struct ActiveSessionRoots {
    paths: Vec<PathBuf>,
    fail_closed_all: bool,
}

impl ActiveSessionRoots {
    fn protects(&self, candidate: &Path) -> bool {
        if self.fail_closed_all || is_active_runtime_home(candidate) {
            return true;
        }
        let cand = candidate
            .canonicalize()
            .unwrap_or_else(|_| candidate.to_path_buf());
        self.paths
            .iter()
            .any(|active| path_is_within_candidate(active, &cand))
    }
}

fn push_account_key_matching_paths(
    out: &mut Vec<PathBuf>,
    home_canon: &Path,
    account_id: &str,
    provider_opt: Option<&str>,
    routes: Option<&shim::MaestroAgentRoutes>,
    defaults: Option<&shim::ActiveDefaults>,
) {
    let suffix = format!(":{account_id}");
    if let Some(r) = routes {
        for route in r.agents.values() {
            if route.target.account_key == account_id || route.target.account_key.ends_with(&suffix)
            {
                out.push(route.target.env_home.clone());
                out.push(route.target.config_root.clone());
            }
        }
    }
    if let Some(d) = defaults {
        for def in d.tools.values() {
            if def.account_key == account_id || def.account_key.ends_with(&suffix) {
                out.push(def.env_home.clone());
                out.push(def.config_root.clone());
            }
        }
    }
    if account_id.starts_with("claude-")
        || account_id.starts_with("codex-")
        || account_id.starts_with("opencode-")
    {
        out.push(home_canon.join(format!(".{account_id}")));
    }
    out.push(home_canon.join(".crew-homes").join(account_id));
    if let Some(prov) = provider_opt {
        out.push(home_canon.join(format!(".{prov}-{account_id}")));
        out.push(
            home_canon
                .join(".crew-homes")
                .join(format!("{prov}-{account_id}")),
        );
    }
}

fn parse_import_source_path(source: &str) -> Option<PathBuf> {
    let (_provider, raw_path) = source.trim().split_once(':')?;
    let p = PathBuf::from(raw_path);
    p.is_absolute().then_some(p)
}

fn collect_active_session_roots(home_canon: &Path, data_dir: Option<&Path>) -> ActiveSessionRoots {
    let mut paths = Vec::new();
    let Some(dd) = data_dir else {
        return ActiveSessionRoots {
            paths,
            fail_closed_all: false,
        };
    };

    let routes = shim::read_maestro_agent_routes(dd).ok().flatten();
    let defaults = shim::read_defaults(dd).ok().flatten();

    // 1. Inspect active Maestro turn records with live PID liveness checks.
    for rec in shim::read_maestro_turn_records(dd) {
        if !shim::is_turn_pid_alive(&rec) {
            continue;
        }
        if let Some(cfg) = rec.config_root {
            paths.push(cfg);
        }
        if let Some(ref r) = routes
            && let Some(route) = r.agents.get(&rec.agent_id)
        {
            paths.push(route.target.env_home.clone());
            paths.push(route.target.config_root.clone());
        }
        if let Some(ref key) = rec.account_key {
            if let Some(p) = parse_import_source_path(key) {
                paths.push(p);
            }
            let id_tail = key.rsplit(':').next().unwrap_or(key.as_str());
            push_account_key_matching_paths(
                &mut paths,
                home_canon,
                id_tail,
                Some(rec.tool.provider_key()),
                routes.as_ref(),
                defaults.as_ref(),
            );
        }
    }

    // 2. Inspect active SQLite session leases (and contended conversation locks) in data_dir.
    let conn = match open_existing_sqlite_readonly(dd) {
        Ok(Some(conn)) => conn,
        Ok(None) => {
            return ActiveSessionRoots {
                paths,
                fail_closed_all: false,
            };
        }
        Err(_) => {
            // Fail closed during planning if state.sqlite3 exists but is busy/corrupt.
            return ActiveSessionRoots {
                paths,
                fail_closed_all: true,
            };
        }
    };

    let has_table = |table: &str| -> Result<bool> {
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table],
            |r| r.get(0),
        )?)
    };

    let has_leases = match has_table("leases") {
        Ok(v) => v,
        Err(_) => {
            return ActiveSessionRoots {
                paths,
                fail_closed_all: true,
            };
        }
    };
    let has_imports = has_table("imports").unwrap_or(false);
    let has_accounts = has_table("accounts").unwrap_or(false);

    if has_leases {
        let now = crate::now_ms();
        let leased_ids: Result<Vec<String>> = (|| {
            let mut stmt =
                conn.prepare("SELECT DISTINCT account_id FROM leases WHERE expires > ?1")?;
            let rows = stmt.query_map([now], |r| r.get::<_, String>(0))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })();
        let Ok(leased_ids) = leased_ids else {
            return ActiveSessionRoots {
                paths,
                fail_closed_all: true,
            };
        };

        for account_id in leased_ids {
            if has_imports
                && let Ok(mut stmt) =
                    conn.prepare("SELECT source FROM imports WHERE account_id = ?1")
                && let Ok(rows) = stmt.query_map([&account_id], |r| r.get::<_, String>(0))
            {
                for src in rows.flatten() {
                    if let Some(p) = parse_import_source_path(&src) {
                        paths.push(p);
                    }
                }
            }
            let import_marker = dd
                .join("profiles")
                .join(&account_id)
                .join(".trogdor-import");
            if let Ok(raw_marker) = profiles::read_bounded(&import_marker, 4096)
                && let Ok(marker_str) = std::str::from_utf8(&raw_marker)
                && let Some(p) = parse_import_source_path(marker_str)
            {
                paths.push(p);
            }
            let provider_str: Option<String> = if has_accounts {
                conn.query_row(
                    "SELECT provider FROM accounts WHERE id = ?1",
                    [&account_id],
                    |r| r.get(0),
                )
                .ok()
            } else {
                None
            };
            push_account_key_matching_paths(
                &mut paths,
                home_canon,
                &account_id,
                provider_str.as_deref(),
                routes.as_ref(),
                defaults.as_ref(),
            );
        }
    }

    ActiveSessionRoots {
        paths,
        fail_closed_all: false,
    }
}

/// Discover non-native extra multi-account profile directories under `home`
/// (`~/.claude-*`, `~/.codex-*`, `~/.opencode-*`, and `~/.crew-homes/*`),
/// strictly excluding all native single-account directories (`~/.claude`, `~/.codex`,
/// `~/.grok`, `~/.gemini`, `~/.antigravity`, `~/.claude.json`, `~/.config/crew`).
pub fn discover_extra_profile_dirs(home: &Path) -> Vec<ExtraProfileTarget> {
    let default_dd = maestro::trogdor_data_dir(home);
    discover_extra_profile_dirs_with_data_dir(home, Some(&default_dd))
}

/// Variant of `discover_extra_profile_dirs` that also inspects active Maestro turn records and
/// active SQLite session leases in `data_dir` to protect profiles used by other live terminals.
pub fn discover_extra_profile_dirs_with_data_dir(
    home: &Path,
    data_dir: Option<&Path>,
) -> Vec<ExtraProfileTarget> {
    let mut found = Vec::new();
    let Ok(home_canon) = home.canonicalize() else {
        return found;
    };
    let active_roots = collect_active_session_roots(&home_canon, data_dir);

    if let Ok(entries) = fs::read_dir(&home_canon) {
        let mut names: Vec<_> = entries.flatten().collect();
        names.sort_by_key(|e| e.file_name());
        for entry in names {
            let fname = entry.file_name();
            let Some(name) = fname.to_str() else {
                continue;
            };
            if PROTECTED_HOME_DIRS.contains(&name) || name == ".claude.json" {
                continue;
            }
            let kind = if name.starts_with(".claude-") {
                "Extra Claude profile"
            } else if name.starts_with(".codex-") {
                "Extra Codex profile"
            } else if name.starts_with(".opencode-") {
                "Extra OpenCode profile"
            } else {
                continue;
            };
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_dir() && !profiles::is_link(&meta) {
                continue;
            }
            let keychain_service = if name.starts_with(".claude-") && !profiles::is_link(&meta) {
                claude_keychain_service_for_extra_profile(&path, &home_canon)
            } else {
                None
            };
            found.push(ExtraProfileTarget {
                active_session_home: active_roots.protects(&path),
                path,
                kind: kind.to_string(),
                keychain_service,
            });
        }
    }

    let crew_homes = home_canon.join(".crew-homes");
    if let Ok(meta) = fs::symlink_metadata(&crew_homes)
        && !profiles::is_link(&meta)
        && meta.is_dir()
        && let Ok(entries) = fs::read_dir(&crew_homes)
    {
        let mut names: Vec<_> = entries.flatten().collect();
        names.sort_by_key(|e| e.file_name());
        for entry in names {
            let path = entry.path();
            let Ok(emeta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !emeta.is_dir() && !profiles::is_link(&emeta) {
                continue;
            }
            found.push(ExtraProfileTarget {
                active_session_home: active_roots.protects(&path),
                path,
                kind: "Isolated Virtual-$HOME profile".to_string(),
                keychain_service: None,
            });
        }
    }

    found
}

#[cfg(target_os = "macos")]
const MACOS_SECURITY_BIN: &str = "/usr/bin/security";

#[cfg(target_os = "macos")]
fn build_macos_security_command(args: &[&str]) -> Result<std::process::Command> {
    let real_home = crate::shim::os_home_dir()
        .context("Could not resolve real macOS user home directory for /usr/bin/security.")?;
    let mut cmd = std::process::Command::new(MACOS_SECURITY_BIN);
    cmd.env_clear()
        .env("HOME", &real_home)
        .env("USERPROFILE", &real_home)
        .env("PATH", "/usr/bin:/bin")
        .stdin(std::process::Stdio::null())
        .args(args);
    Ok(cmd)
}

#[cfg(target_os = "macos")]
fn macos_keychain_service_exists(service: &str) -> bool {
    if !service.starts_with("Claude Code-credentials-") || service == "Claude Code-credentials" {
        return false;
    }
    let Ok(mut cmd) = build_macos_security_command(&["find-generic-password", "-s", service])
    else {
        return false;
    };
    cmd.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(target_os = "macos"))]
fn macos_keychain_service_exists(_service: &str) -> bool {
    false
}

#[cfg(target_os = "macos")]
fn delete_macos_extra_keychain_service(service: &str) -> Result<bool> {
    ensure!(
        service.starts_with("Claude Code-credentials-")
            && service != "Claude Code-credentials"
            && service.len() == "Claude Code-credentials-".len() + 8,
        "Refusing to delete non-hashed or default Keychain service: {service}"
    );
    if !macos_keychain_service_exists(service) {
        return Ok(false);
    }
    let out = build_macos_security_command(&["delete-generic-password", "-s", service])?
        .output()
        .context("Failed to run /usr/bin/security")?;
    ensure!(
        out.status.success(),
        "Could not delete Keychain item {service}: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(true)
}

#[cfg(not(target_os = "macos"))]
fn delete_macos_extra_keychain_service(_service: &str) -> Result<bool> {
    Ok(false)
}

/// Build a read-only preview of resetting the local machine back to a clean single-account baseline
/// (as if Trogdor, PATH shims, Maestro shim wiring, and extra multi-account profiles were never installed).
pub fn plan_reset_system_at_data_dir(data_dir: &Path, opts: ResetSystemOptions) -> ResetSystemPlan {
    match resolve_system_home() {
        Some(home) => plan_reset_system_at_data_dir_with_home(data_dir, opts, &home),
        None => ResetSystemPlan {
            steps: vec![UninstallStep {
                id: "home_unavailable".to_string(),
                label: "Locate home directory".to_string(),
                detail: "Could not locate user home directory.".to_string(),
                will_modify: false,
            }],
            extra_profiles: Vec::new(),
            keychain_services: Vec::new(),
            preserves_note: reset_preserves_note(),
        },
    }
}

fn reset_preserves_note() -> String {
    "Native single-account logins (~/.claude, ~/.claude.json, ~/.codex, ~/.grok, ~/.gemini, and default 'Claude Code-credentials' Keychain) are NEVER touched."
        .to_string()
}

pub fn plan_reset_system_at_data_dir_with_home(
    data_dir: &Path,
    opts: ResetSystemOptions,
    home: &Path,
) -> ResetSystemPlan {
    let base = plan_uninstall_at_data_dir_with_home(
        data_dir,
        UninstallOptions {
            dry_run: true,
            purge_defaults: true,
            purge_data: true,
            stop_monitor: opts.stop_monitor,
        },
        home,
    );
    let mut steps = base.steps;

    let home_canon = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    let rel_display = |p: &Path| -> String {
        p.strip_prefix(&home_canon)
            .or_else(|_| p.strip_prefix(home))
            .unwrap_or(p)
            .display()
            .to_string()
    };

    let extra_profiles = discover_extra_profile_dirs_with_data_dir(home, Some(data_dir));
    let removable_profiles: Vec<&ExtraProfileTarget> = extra_profiles
        .iter()
        .filter(|p| !p.active_session_home)
        .collect();
    let protected_profiles: Vec<&ExtraProfileTarget> = extra_profiles
        .iter()
        .filter(|p| p.active_session_home)
        .collect();

    let profile_names: Vec<String> = removable_profiles
        .iter()
        .map(|p| rel_display(&p.path))
        .collect();
    let protected_names: Vec<String> = protected_profiles
        .iter()
        .map(|p| rel_display(&p.path))
        .collect();

    steps.push(UninstallStep {
        id: "remove_extra_profiles".to_string(),
        label: "Remove extra multi-account profile folders".to_string(),
        detail: if !opts.remove_extra_profiles {
            format!(
                "Preserved ({} extra profile folder(s) kept on disk).",
                extra_profiles.len()
            )
        } else if removable_profiles.is_empty() {
            if !protected_names.is_empty() {
                format!(
                    "No inactive extra profile folders to remove (protected {} active live session profile(s): {}).",
                    protected_names.len(),
                    protected_names.join(", ")
                )
            } else {
                "No extra multi-account profile folders found.".to_string()
            }
        } else {
            let suffix = if !protected_names.is_empty() {
                format!(
                    " (protected {} active live session profile(s): {})",
                    protected_names.len(),
                    protected_names.join(", ")
                )
            } else {
                String::new()
            };
            format!(
                "Remove {} folder(s) without following symlinks: {}{suffix}",
                removable_profiles.len(),
                profile_names.join(", ")
            )
        },
        will_modify: opts.remove_extra_profiles && !removable_profiles.is_empty(),
    });

    let mut keychain_services = Vec::new();
    for p in &removable_profiles {
        if let Some(svc) = &p.keychain_service
            && macos_keychain_service_exists(svc)
            && !keychain_services.contains(svc)
        {
            keychain_services.push(svc.clone());
        }
    }
    let protected_claude_names: Vec<String> = protected_profiles
        .iter()
        .filter(|p| p.keychain_service.is_some())
        .map(|p| rel_display(&p.path))
        .collect();

    steps.push(UninstallStep {
        id: "remove_extra_keychain".to_string(),
        label: "Clear non-default Claude Keychain items".to_string(),
        detail: if !opts.remove_extra_keychain {
            "Preserved (non-default Keychain entries kept).".to_string()
        } else if keychain_services.is_empty() {
            if !protected_claude_names.is_empty() {
                format!(
                    "No inactive non-default hashed Claude Keychain items found (protected active live session Keychain for {}).",
                    protected_claude_names.join(", ")
                )
            } else {
                "No non-default hashed Claude Keychain items found.".to_string()
            }
        } else {
            let protected_note = if !protected_claude_names.is_empty() {
                format!(
                    "; protected active live session Keychain for {}",
                    protected_claude_names.join(", ")
                )
            } else {
                String::new()
            };
            format!(
                "Remove {} hashed Keychain item(s): {} (default 'Claude Code-credentials' stays intact{protected_note}).",
                keychain_services.len(),
                keychain_services.join(", ")
            )
        },
        will_modify: opts.remove_extra_keychain && !keychain_services.is_empty(),
    });

    ResetSystemPlan {
        steps,
        extra_profiles,
        keychain_services,
        preserves_note: reset_preserves_note(),
    }
}

pub fn execute_reset_system_at_data_dir(
    data_dir: &Path,
    opts: ResetSystemOptions,
) -> Result<ResetSystemOutcome> {
    let home = resolve_system_home().context("Could not locate user home directory.")?;
    execute_reset_system_at_data_dir_with_home(data_dir, opts, &home)
}

pub fn execute_reset_system_at_data_dir_with_home(
    data_dir: &Path,
    opts: ResetSystemOptions,
    home: &Path,
) -> Result<ResetSystemOutcome> {
    reject_protected_data_dir(data_dir, home)?;

    let next_step_hint = "System reset to single-account baseline. Open a fresh terminal (or reload your shell) and launch Trogdor to run first-run onboarding cleanly.".to_string();

    if opts.dry_run {
        let plan = plan_reset_system_at_data_dir_with_home(data_dir, opts, home);
        let reverted = plan
            .steps
            .iter()
            .filter(|s| s.will_modify)
            .map(|s| format!("[dry-run] {}: {}", s.label, s.detail))
            .collect();
        let skipped = plan
            .steps
            .iter()
            .filter(|s| !s.will_modify)
            .map(|s| format!("{}: {}", s.label, s.detail))
            .collect();
        let shell_reload_hint = if !cfg!(windows)
            && plan
                .steps
                .iter()
                .any(|s| s.id == "uninstall_shims" && s.will_modify)
        {
            Some(shim::shell_reload_snippet_for_home(home))
        } else {
            None
        };
        return Ok(ResetSystemOutcome {
            dry_run: true,
            reverted,
            skipped,
            warnings: Vec::new(),
            shell_reload_hint,
            next_step_hint,
        });
    }

    ensure!(
        !is_demo_at_data_dir(data_dir)?,
        "Refusing reset-system on a demonstration store."
    );
    validate_purge_owned_store_preflight(
        data_dir,
        home,
        opts.allow_active_desktop,
        !opts.stop_monitor,
    )?;

    let extra_profiles = discover_extra_profile_dirs_with_data_dir(home, Some(data_dir));

    // Phase 1: Full clean-revert of monitor, Maestro shims, PATH shims, shell RC blocks,
    // saved defaults, setup state, and Trogdor-owned store data.
    let base = execute_uninstall_at_data_dir_with_home_inner(
        data_dir,
        UninstallOptions {
            dry_run: false,
            purge_defaults: true,
            purge_data: true,
            stop_monitor: opts.stop_monitor,
        },
        home,
        opts.allow_active_desktop,
    )?;

    let mut reverted = base.reverted;
    let mut skipped = base.skipped;
    let mut warnings = base.warnings;

    // Clean up empty ~/.trogdor directory after shims are removed.
    let trogdor_dot = home.join(".trogdor");
    if let Ok(meta) = fs::symlink_metadata(&trogdor_dot)
        && !profiles::is_link(&meta)
        && meta.is_dir()
    {
        let _ = fs::remove_file(trogdor_dot.join(".shims.lock"));
        let _ = fs::remove_dir(trogdor_dot.join("shims"));
        if fs::remove_dir(&trogdor_dot).is_ok() {
            reverted.push(format!("Removed empty {}.", trogdor_dot.display()));
        }
    }

    // Phase 2: Remove non-default hashed Claude Keychain items BEFORE deleting directories
    // (so canonical path hashes stay exact).
    if opts.remove_extra_keychain {
        let mut deleted_kc = Vec::new();
        for target in &extra_profiles {
            if target.active_session_home || is_active_runtime_home(&target.path) {
                continue;
            }
            if let Some(svc) = &target.keychain_service {
                match delete_macos_extra_keychain_service(svc) {
                    Ok(true) => deleted_kc.push(svc.clone()),
                    Ok(false) => {}
                    Err(e) => warnings.push(format!("Keychain cleanup warning ({svc}): {e}")),
                }
            }
        }
        if !deleted_kc.is_empty() {
            reverted.push(format!(
                "Removed {} non-default Claude Keychain item(s): {}.",
                deleted_kc.len(),
                deleted_kc.join(", ")
            ));
        } else {
            skipped.push("No non-default Claude Keychain items to remove.".to_string());
        }
    } else {
        skipped.push(
            "Preserved non-default Keychain items (remove_extra_keychain=false).".to_string(),
        );
    }

    // Phase 3: Remove extra multi-account profile directories without ever following symlinks.
    if opts.remove_extra_profiles {
        let mut removed_dirs = Vec::new();
        let home_canon = home
            .canonicalize()
            .context("User home directory could not be canonicalized.")?;
        for target in &extra_profiles {
            if target.active_session_home || is_active_runtime_home(&target.path) {
                warnings.push(format!(
                    "Skipped active session home {} (close that agent first to remove it).",
                    target.path.display()
                ));
                continue;
            }
            // Extra fail-closed protection: never remove any native protected dir.
            let name = target
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if PROTECTED_HOME_DIRS.contains(&name) || target.path == home_canon {
                warnings.push(format!(
                    "Refused protected native path {}.",
                    target.path.display()
                ));
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&target.path) else {
                continue;
            };
            let res = if profiles::is_link(&meta) {
                fs::remove_file(&target.path).map_err(anyhow::Error::from)
            } else {
                profiles::delete_isolated_keychain_passphrase(&target.path);
                let mut budget = MAX_PURGE_ENTRIES * 4;
                remove_dir_nofollow(&target.path, 0, &mut budget)
            };
            match res {
                Ok(()) => removed_dirs.push(target.path.display().to_string()),
                Err(e) => warnings.push(format!("Could not remove {}: {e}", target.path.display())),
            }
        }
        // Remove ~/.crew-homes if now empty.
        let crew_homes = home_canon.join(".crew-homes");
        if fs::remove_dir(&crew_homes).is_ok() {
            reverted.push(format!("Removed empty {}.", crew_homes.display()));
        }
        if !removed_dirs.is_empty() {
            reverted.push(format!(
                "Removed {} extra profile folder(s): {}.",
                removed_dirs.len(),
                removed_dirs.join(", ")
            ));
        } else {
            skipped.push("No extra profile folders removed.".to_string());
        }
    } else {
        skipped.push("Preserved extra profile folders (remove_extra_profiles=false).".to_string());
    }

    Ok(ResetSystemOutcome {
        dry_run: false,
        reverted,
        skipped,
        warnings,
        shell_reload_hint: base.shell_reload_hint,
        next_step_hint,
    })
}

/// Read-only pre-flight check verifying `data_dir` is safe to purge and neither `desktop.lock`
/// nor (when `check_monitor_lock` is true) `monitor.lock` is held. Returns `Ok(None)` when
/// `data_dir` does not exist on disk yet.
fn validate_purge_owned_store_preflight(
    data_dir: &Path,
    home: &Path,
    allow_active_desktop: bool,
    check_monitor_lock: bool,
) -> Result<Option<PathBuf>> {
    reject_protected_data_dir(data_dir, home)?;

    match fs::symlink_metadata(data_dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(root_meta) => {
            ensure!(
                !profiles::is_link(&root_meta) && root_meta.is_dir(),
                "Refusing to purge: Trogdor data directory must be a real directory, not a symbolic link."
            );
        }
    }
    let root_canon = data_dir
        .canonicalize()
        .context("Trogdor data directory could not be canonicalized.")?;

    for name in OWNED_STORE_FILES {
        let path = root_canon.join(name);
        if let Ok(meta) = fs::symlink_metadata(&path) {
            ensure!(
                !profiles::is_link(&meta) && meta.is_file(),
                "Refusing to purge unsafe or symlinked file {}.",
                path.display()
            );
            ensure!(
                path.canonicalize()?.parent() == Some(root_canon.as_path()),
                "Refusing to purge path outside Trogdor data directory."
            );
        }
    }
    for name in OWNED_STORE_DIRS {
        let path = root_canon.join(name);
        if let Ok(meta) = fs::symlink_metadata(&path) {
            ensure!(
                !profiles::is_link(&meta) && meta.is_dir(),
                "Refusing to purge unsafe or symlinked directory {}.",
                path.display()
            );
            let dir_canon = path.canonicalize()?;
            ensure!(
                dir_canon.parent() == Some(root_canon.as_path()),
                "Refusing to purge directory outside Trogdor data directory."
            );
        }
    }

    if !allow_active_desktop && is_lock_contended(&root_canon.join("desktop.lock"))? {
        bail!("Close Trogdor Desktop before running --purge-data.");
    }
    if check_monitor_lock && is_lock_contended(&root_canon.join("monitor.lock"))? {
        bail!("Stop the Trogdor background monitor before running --purge-data.");
    }
    Ok(Some(root_canon))
}

fn purge_owned_store_data_at_dir(
    data_dir: &Path,
    home: &Path,
    allow_active_desktop: bool,
) -> Result<usize> {
    let Some(root_canon) =
        validate_purge_owned_store_preflight(data_dir, home, allow_active_desktop, true)?
    else {
        return Ok(0);
    };

    // Phase 2: Remove validated owned files and directories without ever following symlinks.
    let mut removed = 0usize;
    for name in OWNED_STORE_FILES {
        if allow_active_desktop && *name == "desktop.lock" {
            continue;
        }
        let path = root_canon.join(name);
        if fs::symlink_metadata(&path).is_ok() {
            fs::remove_file(&path)?;
            removed += 1;
        }
    }
    let mut budget = MAX_PURGE_ENTRIES;
    for name in OWNED_STORE_DIRS {
        let path = root_canon.join(name);
        if fs::symlink_metadata(&path).is_ok() {
            remove_dir_nofollow(&path, 0, &mut budget)?;
            removed += 1;
        }
    }
    Ok(removed)
}

fn remove_dir_nofollow(dir: &Path, depth: usize, budget: &mut usize) -> Result<()> {
    ensure!(
        depth <= MAX_PURGE_DEPTH,
        "Refusing to purge directory exceeding maximum depth."
    );
    let meta = fs::symlink_metadata(dir)?;
    ensure!(
        !profiles::is_link(&meta) && meta.is_dir(),
        "Refusing to recurse into non-directory or symlink {}.",
        dir.display()
    );
    for entry in fs::read_dir(dir)? {
        ensure!(
            *budget > 0,
            "Refusing to purge directory exceeding entry limit."
        );
        *budget -= 1;
        let entry = entry?;
        let path = entry.path();
        let entry_meta = fs::symlink_metadata(&path)?;
        if !profiles::is_link(&entry_meta) && entry_meta.is_dir() {
            remove_dir_nofollow(&path, depth + 1, budget)?;
        } else {
            // Unlinks regular files or symlink/junction inodes directly without following targets.
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if entry_meta.file_attributes() & 0x10 != 0 {
                    fs::remove_dir(&path)?;
                    continue;
                }
            }
            fs::remove_file(&path)?;
        }
    }
    fs::remove_dir(dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_demo_at_data_dir_handles_absent_db_missing_table_and_fails_closed_on_corrupt_or_busy() {
        let dir = tempfile::tempdir().unwrap();

        // 1. Absent state.sqlite3 -> Ok(false)
        let absent = dir.path().join("absent");
        fs::create_dir_all(&absent).unwrap();
        assert!(!is_demo_at_data_dir(&absent).unwrap());

        // 2. Clean SQLite DB without metadata table -> Ok(false)
        let bare = dir.path().join("bare");
        fs::create_dir_all(&bare).unwrap();
        {
            let conn = Connection::open(bare.join("state.sqlite3")).unwrap();
            conn.execute_batch("CREATE TABLE unrelated(id INTEGER PRIMARY KEY);")
                .unwrap();
        }
        assert!(!is_demo_at_data_dir(&bare).unwrap());

        // 3. Corrupt state.sqlite3 -> Err (fail-closed)
        let corrupt = dir.path().join("corrupt");
        fs::create_dir_all(&corrupt).unwrap();
        fs::write(corrupt.join("state.sqlite3"), b"not-a-valid-sqlite3-header").unwrap();
        assert!(is_demo_at_data_dir(&corrupt).is_err());

        // 4. Exclusive SQLite lock (SQLITE_BUSY) -> Err (fail-closed)
        let busy_dir = dir.path().join("busy");
        let _store = Store::open(&busy_dir).unwrap();
        let locker = Connection::open(busy_dir.join("state.sqlite3")).unwrap();
        locker
            .execute_batch(
                "PRAGMA journal_mode=DELETE;
                 PRAGMA locking_mode=EXCLUSIVE;
                 BEGIN EXCLUSIVE;
                 INSERT OR REPLACE INTO metadata VALUES('lock_holder','1');",
            )
            .unwrap();
        assert!(is_demo_at_data_dir(&busy_dir).is_err());
        drop(locker);
        assert!(!is_demo_at_data_dir(&busy_dir).unwrap());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_security_command_uses_absolute_path_and_scrubbed_env() {
        let cmd = build_macos_security_command(&[
            "find-generic-password",
            "-s",
            "Claude Code-credentials-12345678",
        ])
        .unwrap();
        assert_eq!(cmd.get_program(), OsStr::new("/usr/bin/security"));
        let envs: std::collections::HashMap<_, _> = cmd
            .get_envs()
            .filter_map(|(k, v)| v.map(|val| (k.to_os_string(), val.to_os_string())))
            .collect();
        assert_eq!(envs.get(OsStr::new("PATH")), Some(&"/usr/bin:/bin".into()));
        let expected_home = crate::shim::os_home_dir().unwrap();
        assert_eq!(
            envs.get(OsStr::new("HOME")),
            Some(&expected_home.clone().into_os_string())
        );
        // Ambient variables must be cleared (only HOME, USERPROFILE, PATH retained).
        assert_eq!(envs.len(), 3, "unexpected inherited envs: {envs:?}");
    }
}
