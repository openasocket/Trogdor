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
    SETUP_STATE_FILE,
    "active-defaults.json",
    "active-defaults.lock",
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
    "native-sign-in",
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
    let demo: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM metadata WHERE name='demo' AND value='true')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(false);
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

    let mut reverted = Vec::new();
    let mut skipped = Vec::new();
    let mut warnings = Vec::new();
    let mut shell_reload_hint = None;

    // Step 1: Stop background monitor (never kills running provider CLIs).
    if opts.stop_monitor {
        if monitor_appears_active_at_data_dir(data_dir) {
            let db_path = data_dir.join("state.sqlite3");
            if let Ok(meta) = fs::symlink_metadata(&db_path) {
                ensure!(
                    !profiles::is_link(&meta) && meta.is_file(),
                    "Unsafe link in Trogdor storage."
                );
                let store = Store::open(data_dir)?;
                store.require_live()?;
                service::stop(&store)?;
                reverted.push(
                    "Stopped Trogdor background monitor (running CLI processes unaffected)."
                        .to_string(),
                );
            } else {
                bail!(
                    "Background monitor lock is held without a state database; stop the monitor before uninstalling."
                );
            }
        } else {
            skipped.push("Background monitor was not running.".to_string());
        }
    } else {
        skipped.push("Skipped stopping background monitor (stop_monitor=false).".to_string());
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
        let removed_count = purge_owned_store_data_at_dir(data_dir, home)?;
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

fn purge_owned_store_data_at_dir(data_dir: &Path, home: &Path) -> Result<usize> {
    reject_protected_data_dir(data_dir, home)?;

    match fs::symlink_metadata(data_dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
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

    // Phase 1: Validate top-level owned targets and active process locks fail-closed before removing anything.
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

    if is_lock_contended(&root_canon.join("desktop.lock"))? {
        bail!("Close Trogdor Desktop before running --purge-data.");
    }
    if is_lock_contended(&root_canon.join("monitor.lock"))? {
        bail!("Stop the Trogdor background monitor before running --purge-data.");
    }

    // Phase 2: Remove validated owned files and directories without ever following symlinks.
    let mut removed = 0usize;
    for name in OWNED_STORE_FILES {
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
