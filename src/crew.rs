//! Local inventory and transcript observation. Crew is optional read-only registry metadata.
//! Native quota probes are owned by `quota`; this reader never runs a harness.
use crate::{
    analytics::{Metrics, Sample},
    discovery, profiles,
    usage::{Limit, Scanner, Source},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
const HARNESSES: [&str; 8] = [
    "claude",
    "codex",
    "antigravity",
    "grok",
    "gemini",
    "opencode",
    "pi",
    "copilot",
];
mod telemetry;

/// Process presence is a UI hint, never evidence that a routing decision is safe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Availability {
    pub detected: bool,
    pub running: Option<bool>,
}
impl Availability {
    pub fn inspect(locations: &Locations) -> Self {
        let running = running_process();
        Self {
            detected: locations.detected() || running == Some(true),
            running,
        }
    }
    pub fn label(self) -> &'static str {
        if !self.detected {
            "Crew not detected"
        } else {
            match self.running {
                Some(true) => "Crew process running",
                Some(false) => "Crew detected · not running",
                None => "Crew detected · runtime unconfirmed",
            }
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
fn is_crew_executable(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|s| s.to_str()),
        Some("crew" | "crew-tauri" | "Crew" | "crew.exe" | "crew-tauri.exe" | "Crew.exe")
    )
}

// Query OS metadata in-process. Never run a discovered executable or spawn ps/tasklist.
#[cfg(target_os = "macos")]
fn running_process() -> Option<bool> {
    let mut pids = vec![0i32; 8192];
    let count = unsafe {
        libc::proc_listallpids(
            pids.as_mut_ptr().cast(),
            (pids.len() * size_of::<i32>()) as i32,
        )
    };
    if count <= 0 || count as usize >= pids.len() {
        return None;
    }
    for pid in pids.into_iter().take(count as usize).filter(|pid| *pid > 0) {
        let mut path = [0u8; 4096];
        let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
        if len > 0 {
            use std::os::unix::ffi::OsStrExt;
            let end = path.iter().position(|b| *b == 0).unwrap_or(path.len());
            if is_crew_executable(Path::new(std::ffi::OsStr::from_bytes(&path[..end]))) {
                return Some(true);
            }
        }
    }
    Some(false)
}
#[cfg(target_os = "linux")]
fn running_process() -> Option<bool> {
    for (i, entry) in fs::read_dir("/proc").ok()?.enumerate() {
        if i >= 8192 {
            return None;
        }
        let entry = entry.ok()?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|s| s.parse::<u32>().is_ok())
            && let Ok(path) = fs::read_link(entry.path().join("exe"))
            && is_crew_executable(&path)
        {
            return Some(true);
        }
    }
    Some(false)
}
#[cfg(target_os = "windows")]
fn running_process() -> Option<bool> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE || snap.is_null() {
        return None;
    }
    struct Guard(windows_sys::Win32::Foundation::HANDLE);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    let _guard = Guard(snap);
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    if unsafe { Process32FirstW(snap, &mut entry) } == 0 {
        return None;
    }
    for _ in 0..8192 {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
        if is_crew_executable(Path::new(&name)) {
            return Some(true);
        }
        if unsafe { Process32NextW(snap, &mut entry) } == 0 {
            return Some(false);
        }
    }
    None
}
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn running_process() -> Option<bool> {
    None
}
#[derive(Clone, Debug)]
pub struct Locations {
    pub home: PathBuf,
    pub config: PathBuf,
    pub ledgers: Vec<PathBuf>,
}
impl Locations {
    pub fn system() -> Result<Self> {
        let (home, config) = discovery::locations()?;
        Ok(Self::new(home, config))
    }
    pub fn new(home: PathBuf, config: PathBuf) -> Self {
        let desktop = if cfg!(target_os = "macos") {
            home.join("Library/Application Support/com.openasocket.crew")
        } else if cfg!(windows) {
            home.join("AppData/Local/com.openasocket.crew")
        } else {
            home.join(".local/share/com.openasocket.crew")
        };
        let mut ledgers = vec![config.join("ledger.db")];
        if desktop != config {
            ledgers.push(desktop.join("ledger.db"));
        }
        Self {
            home,
            config,
            ledgers,
        }
    }
    pub fn detected(&self) -> bool {
        self.ledgers.iter().any(|p| p.exists())
            || self.config.join("registry.json").exists()
            || self
                .home
                .join("Applications/Crew.app/Contents/Info.plist")
                .is_file()
            || Path::new("/Applications/Crew.app/Contents/Info.plist").is_file()
            || std::env::var_os("PATH").is_some_and(|paths| {
                std::env::split_paths(&paths).any(|p| {
                    p.join(if cfg!(windows) { "crew.exe" } else { "crew" })
                        .is_file()
                })
            })
            || self
                .home
                .join(".config/crew/active-accounts/state.json")
                .exists()
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Account {
    pub key: String,
    pub id: String,
    pub harness: String,
    pub label: String,
    pub health: String,
    pub strategy: String,
    pub active: bool,
    pub updated_at: i64,
    pub cached_quota: Option<f64>,
    pub reset_at: Option<i64>,
    pub crew_tokens: u64,
    pub crew_velocity: f64,
    pub estimated_api_usd: Option<f64>,
    pub verified_value: f64,
    pub active_sessions: usize,
    pub limits: Vec<Limit>,
    pub vendor_source: String,
    pub plan_type: Option<String>,
    #[serde(default)]
    pub quota_status: String,
    #[serde(default)]
    pub quota_summary: Option<String>,
    #[serde(default)]
    pub quota_checked_at: i64,
    #[serde(default)]
    pub reset_credits: Option<crate::quota::ResetCredits>,
    #[serde(default)]
    pub extra_usage: Option<crate::quota::ExtraUsage>,
    #[serde(default)]
    pub account_uuid: Option<String>,
    #[serde(default)]
    pub account_org: Option<String>,
    #[serde(default)]
    pub duplicate_identity_of: Vec<String>,
    pub metrics: Metrics,
    pub coverage: String,
    #[serde(skip)]
    pub root: PathBuf,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Handoff {
    pub id: String,
    pub from: String,
    pub to: String,
    pub reason: String,
    pub resume_mode: String,
    pub status: String,
    pub at: i64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProviderUsage {
    pub harness: String,
    pub accounts: usize,
    pub metrics: Metrics,
    pub unassigned_tokens_24h: u64,
    pub coverage: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub observed_at: i64,
    pub accounts: Vec<Account>,
    pub providers: Vec<ProviderUsage>,
    pub metrics: Metrics,
    pub handoffs: Vec<Handoff>,
    pub notices: Vec<String>,
    pub source_files: usize,
    pub bytes_read: u64,
    pub scan_ms: u64,
}
impl Snapshot {
    pub fn fresh(&self, now: i64) -> bool {
        self.observed_at > 0 && now >= self.observed_at && now - self.observed_at < 15_000
    }
    pub fn burn(&self, now: i64) -> f64 {
        if self.fresh(now) && !self.providers.is_empty() {
            self.providers
                .iter()
                .filter(|p| p.metrics.fresh(now))
                .map(|p| crate::analytics::finite_non_neg(p.metrics.velocity))
                .fold(0.0f64, |acc, v| {
                    let s = acc + v;
                    if s.is_finite() { s } else { f64::MAX }
                })
        } else if self.fresh(now) && self.metrics.fresh(now) {
            crate::analytics::finite_non_neg(self.metrics.velocity)
        } else {
            0.
        }
    }
}
fn safe_text(s: &str, n: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(n).collect()
}
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn no_links(path: &Path) -> Result<()> {
    for p in path.ancestors() {
        if let Ok(m) = fs::symlink_metadata(p) {
            ensure!(!profiles::is_link(&m), "Crew ledger path contains a link.");
        }
    }
    Ok(())
}
pub(crate) struct PrivateLedger {
    pub(crate) connection: Connection,
    _directory: tempfile::TempDir,
}
/// SQLite may write its shared-memory sidecar even for READ_ONLY connections. Work on a
/// stable private copy of db + WAL instead; never open the source with SQLite.
pub(crate) fn connect(path: &Path) -> Result<PrivateLedger> {
    no_links(path)?;
    let wal = PathBuf::from(format!("{}-wal", path.display()));
    for suffix in ["-wal", "-shm", "-journal"] {
        let p = PathBuf::from(format!("{}{suffix}", path.display()));
        if fs::symlink_metadata(&p).is_ok() {
            no_links(&p)?;
            ensure!(fs::metadata(&p)?.is_file(), "Unsafe Crew sidecar.");
            if suffix == "-journal" {
                ensure!(
                    fs::metadata(&p)?.len() == 0,
                    "Crew rollback journal is active; retry later."
                );
            }
        }
    }
    let stamp = |p: &Path| -> Result<Option<(u64, Option<std::time::SystemTime>)>> {
        match fs::symlink_metadata(p) {
            Ok(m) => {
                ensure!(m.is_file() && !profiles::is_link(&m), "Unsafe ledger.");
                Ok(Some((m.len(), m.modified().ok())))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    };
    for _ in 0..3 {
        let before = (stamp(path)?, stamp(&wal)?);
        let db = profiles::read_bounded(path, 64 * 1024 * 1024)?;
        let wal_bytes = if before.1.is_some() {
            Some(profiles::read_bounded(&wal, 64 * 1024 * 1024)?)
        } else {
            None
        };
        if before != (stamp(path)?, stamp(&wal)?) {
            continue;
        }
        let dir = tempfile::Builder::new()
            .prefix("trogdor-observer-")
            .tempdir()?;
        let copied = dir.path().join("ledger.db");
        profiles::write_private_new(&copied, &db)?;
        if let Some(bytes) = wal_bytes {
            profiles::write_private_new(&dir.path().join("ledger.db-wal"), &bytes)?;
        }
        let c = Connection::open_with_flags(
            &copied,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        c.busy_timeout(Duration::from_millis(150))?;
        c.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; BEGIN;")?;
        return Ok(PrivateLedger {
            connection: c,
            _directory: dir,
        });
    }
    anyhow::bail!("Crew is updating the ledger; retain the last observation and retry.")
}
fn table(c: &Connection, name: &str) -> bool {
    c.query_row(
        "SELECT type='table' FROM sqlite_master WHERE name=?1",
        [name],
        |r| r.get(0),
    )
    .unwrap_or(false)
}
fn native(h: &str) -> &str {
    match h {
        "claude" => ".claude",
        "codex" => ".codex",
        "antigravity" => ".gemini/antigravity-cli",
        "grok" => ".grok",
        "gemini" => ".gemini",
        "opencode" => ".local/share/opencode",
        "pi" => ".pi/agent",
        _ => ".copilot",
    }
}
fn is_regular_nonempty(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|m| !profiles::is_link(&m) && m.is_file() && m.len() > 0)
}

fn dir_chain_safe(base: &Path, dir: &Path) -> bool {
    let Ok(rel) = dir.strip_prefix(base) else {
        return false;
    };
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if !std::fs::symlink_metadata(&cur).is_ok_and(|m| !profiles::is_link(&m) && m.is_dir()) {
            return false;
        }
    }
    true
}

fn claude_json_has_oauth(path: &Path) -> bool {
    if !is_regular_nonempty(path) {
        return false;
    }
    let Ok(bytes) = profiles::read_bounded(path, 2 * 1024 * 1024) else {
        return false;
    };
    // Fast pre-check avoids full JSON DOM allocation for empty stub profiles every 5s.
    if !bytes.windows(14).any(|w| w == b"\"oauthAccount\"") {
        return false;
    }
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .is_some_and(|v| {
            v.get("oauthAccount")
                .is_some_and(serde_json::Value::is_object)
        })
}

fn has_profile_auth(base: &Path, h: &str, dir: &Path) -> bool {
    if !dir_chain_safe(base, dir) {
        return false;
    }
    match h {
        "claude" => {
            is_regular_nonempty(&dir.join(".credentials.json"))
                || claude_json_has_oauth(&dir.join(".claude.json"))
                || (dir.file_name().and_then(|s| s.to_str()) == Some(".claude")
                    && dir.parent().is_some_and(|p| {
                        p != base
                            && p.starts_with(base.join(".crew-homes"))
                            && claude_json_has_oauth(&p.join(".claude.json"))
                    }))
        }
        "codex" | "opencode" | "grok" | "pi" => is_regular_nonempty(&dir.join("auth.json")),
        "antigravity" => {
            is_regular_nonempty(&dir.join("antigravity-oauth-token"))
                || is_regular_nonempty(&dir.join("jetski-standalone-oauth-token"))
        }
        "gemini" => is_regular_nonempty(&dir.join("oauth_creds.json")),
        "copilot" => is_regular_nonempty(&dir.join("config.json")),
        _ => false,
    }
}

/// Strip any redundant leading `{harness}-` prefixes so a profile slug is never double- or
/// triple-prefixed (e.g. `claude-fyc`, `claude-claude-fyc`, and `fyc` all normalize to `fyc`).
pub(crate) fn strip_harness_prefixes<'a>(harness: &str, id: &'a str) -> &'a str {
    let mut rest = id;
    let prefix_len = harness.len() + 1;
    while rest.len() > prefix_len
        && rest[..harness.len()].eq_ignore_ascii_case(harness)
        && rest.as_bytes()[harness.len()] == b'-'
    {
        let next = &rest[prefix_len..];
        if next.is_empty() {
            break;
        }
        rest = next;
    }
    rest
}

fn root(home: &Path, h: &str, id: &str) -> PathBuf {
    let lower = id.to_ascii_lowercase();
    let bare = strip_harness_prefixes(h, &lower);
    if bare == "local" {
        return home.join(native(h));
    }
    if matches!(h, "codex" | "claude" | "opencode") {
        // Canonical path is ALWAYS single-prefixed (e.g. `~/.claude-fyc`).
        // Check canonical first so clean re-auth always wins; only fall back read-only to
        // legacy Crew Studio double/triple-prefixed directories or `.crew-homes` slots if
        // they already hold auth.
        let canonical = home.join(format!(".{h}-{bare}"));
        let mut candidates = vec![
            canonical.clone(),
            home.join(format!(".{h}-{h}-{bare}")),
            home.join(format!(".{h}-{h}-{h}-{bare}")),
        ];
        if h == "claude" {
            candidates.push(
                home.join(".crew-homes")
                    .join(format!("{h}-{bare}"))
                    .join(".claude"),
            );
            candidates.push(
                home.join(".crew-homes")
                    .join(format!("{h}-{h}-{bare}"))
                    .join(".claude"),
            );
        }
        for candidate in candidates {
            if has_profile_auth(home, h, &candidate) {
                return candidate;
            }
        }
        canonical
    } else {
        let canonical = home
            .join(".crew-homes")
            .join(format!("{h}-{bare}"))
            .join(native(h));
        let candidates = [
            canonical.clone(),
            home.join(".crew-homes")
                .join(format!("{h}-{h}-{bare}"))
                .join(native(h)),
            home.join(".crew-homes")
                .join(format!("{h}-{h}-{h}-{bare}"))
                .join(native(h)),
        ];
        for candidate in candidates {
            if has_profile_auth(home, h, &candidate) {
                return candidate;
            }
        }
        canonical
    }
}
fn log_names(h: &str) -> &'static [&'static str] {
    match h {
        "claude" => &["projects"],
        "codex" | "pi" => &["sessions"],
        // Grok 1.x stores updates.jsonl under `sessions/`; Grok 2.0+ unified stores
        // per-session usage.json under `agent-host/sessions/`.
        "grok" => &["sessions", "agent-host/sessions"],
        "antigravity" => &["brain"],
        "gemini" => &["tmp"],
        _ => &["sessions"],
    }
}
/// Resolve only known native/profile/shared locations; never a path obtained from a transcript.
/// Returns `(canonical_path, shared_alias)` for one validated relative log directory.
fn source_root_rel(l: &Locations, a: &Account, rel: &str) -> Result<(PathBuf, bool)> {
    let requested = a.root.join(rel);
    let canonical = requested.canonicalize()?;
    let home = l.home.canonicalize()?;
    let native_root = home.join(native(&a.harness));
    let profile = a.root.canonicalize()?;
    let native_target_valid = profile == native_root
        || profile.parent() == Some(home.as_path())
            && profile
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with(&format!(".{}-", a.harness)))
        || profile.starts_with(home.join(".crew-homes"));
    ensure!(
        native_target_valid,
        "Profile alias left the expected provider directories."
    );
    let own = profile.join(rel);
    let native_logs = native_root.join(rel);
    let allowed = [
        own.clone(),
        native_logs.clone(),
        l.config.join("shared-state").join(&a.harness).join(rel),
        home.join(".config/crew/shared-state")
            .join(&a.harness)
            .join(rel),
    ];
    ensure!(
        allowed.iter().any(|p| p == &canonical),
        "Usage alias left the expected shared directory."
    );
    no_links(&canonical)?;
    let shared = canonical != own;
    Ok((canonical, shared))
}
fn source_roots(l: &Locations, a: &Account) -> Vec<(PathBuf, bool)> {
    let mut out = Vec::new();
    for rel in log_names(&a.harness) {
        if let Ok(resolved) = source_root_rel(l, a, rel)
            && !out.iter().any(|(p, _)| p == &resolved.0)
        {
            out.push(resolved);
        }
    }
    out
}
#[derive(Default)]
pub struct Observer {
    scanner: Scanner,
    vendor_path: Option<PathBuf>,
    vendor_cache: BTreeMap<String, (Option<String>, Vec<Limit>)>,
    telemetry_cache: BTreeMap<String, telemetry::Observation>,
}
impl Observer {
    pub fn standalone(&mut self, store: &crate::store::Store, now: i64) -> Result<Snapshot> {
        self.standalone_scheduled(store, now, &Default::default(), true)
    }
    pub fn standalone_scheduled(
        &mut self,
        store: &crate::store::Store,
        now: i64,
        settings: &crate::refresh::Settings,
        force: bool,
    ) -> Result<Snapshot> {
        let started = Instant::now();
        let state = store.snapshot(now)?;
        let mut accounts = BTreeMap::new();
        let mut sources = vec![];
        let mut assignments: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut uuid_owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for view in state.accounts {
            let a = view.account;
            let h = a.provider.to_string();
            let key = format!("{h}:{}", a.id);
            let root = profiles::config_dir(&store.root.join("profiles").join(&a.id), a.provider);
            for rel in log_names(&h) {
                let logs = root.join(rel);
                if logs.is_dir()
                    && std::fs::symlink_metadata(&logs).is_ok_and(|m| !profiles::is_link(&m))
                {
                    sources.push(Source {
                        root: logs,
                        harness: h.clone(),
                        accounts: vec![key.clone()],
                    });
                }
            }
            if h == "claude" {
                // Also inspect `profiles/<id>/.claude/projects` if Claude ran under overridden HOME.
                let nested_logs = root.join(".claude/projects");
                if nested_logs.is_dir()
                    && std::fs::symlink_metadata(&nested_logs).is_ok_and(|m| !profiles::is_link(&m))
                    && !sources.iter().any(|s| s.root == nested_logs)
                {
                    sources.push(Source {
                        root: nested_logs,
                        harness: h.clone(),
                        accounts: vec![key.clone()],
                    });
                }
            }
            let observation = view.observation.as_ref();
            let limits = observation
                .map(|o| {
                    o.windows
                        .iter()
                        .map(|w| Limit {
                            label: w.label.clone(),
                            used_pct: w.used_pct,
                            reset_at: w.resets_at_ms,
                            observed_at: o.observed_at_ms,
                            local_budget: w.key == "local-daily",
                            unconfirmed: !o.quota_complete || w.key == "crew-cached",
                        })
                        .collect()
                })
                .unwrap_or_default();
            let (account_uuid, account_org) = if h == "claude" {
                let identity = crate::quota::claude_account_identity(&root, false).or_else(|| {
                    crate::quota::claude_account_identity(&root.join(".claude"), false)
                });
                collect_claude_session_files(&root, &a.id, &mut assignments);
                collect_claude_session_files(&root.join(".claude"), &a.id, &mut assignments);
                for hist in [
                    root.join("history.jsonl"),
                    root.join(".claude/history.jsonl"),
                ] {
                    if let Ok(bytes) = profiles::read_bounded(&hist, 8 * 1024 * 1024) {
                        for line in bytes.split(|b| *b == b'\n') {
                            if line.len() > 256 * 1024 {
                                continue;
                            }
                            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(line)
                                && let Some(sid) = v
                                    .get("sessionId")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| s.len() <= 160)
                            {
                                assignments
                                    .entry(sid.into())
                                    .or_default()
                                    .insert(a.id.clone());
                            }
                        }
                    }
                }
                if let Some(id) = identity {
                    uuid_owners
                        .entry(id.account_uuid.clone())
                        .or_default()
                        .insert(a.id.clone());
                    (Some(id.account_uuid), id.org_name)
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            };
            accounts.insert(
                key.clone(),
                Account {
                    key,
                    id: a.id.clone(),
                    label: a.id,
                    harness: h,
                    health: view.readiness.to_string(),
                    strategy: state.policy.strategy.to_string(),
                    active: view.active,
                    active_sessions: view.sessions,
                    updated_at: observation.map_or(0, |o| o.observed_at_ms),
                    limits,
                    vendor_source: observation.map_or_else(String::new, |o| {
                        match o.source.as_str() {
                            "provider_rate_limits" => "Provider quota probe".into(),
                            _ => "Local observation".into(),
                        }
                    }),
                    account_uuid,
                    account_org,
                    root,
                    coverage: "Private profile logs".into(),
                    ..Default::default()
                },
            );
        }
        let scan = self
            .scanner
            .scan_scheduled(&sources, now, settings, force)?;
        let mut result = Snapshot {
            observed_at: now,
            ..Default::default()
        };
        aggregate(
            &mut result,
            accounts,
            &scan,
            &assignments,
            &uuid_owners,
            now,
        );
        result.scan_ms = started.elapsed().as_millis() as u64;
        if !scan.partial.is_empty() {
            result
                .notices
                .push("Some local history could not be read completely.".into());
        }
        Ok(result)
    }
    pub fn read(&mut self, l: &Locations, now: i64) -> Result<Snapshot> {
        self.read_sources(l, now, true)
    }
    /// Trogdor owns collection. Crew is optional registry/attribution metadata only.
    pub fn read_independent(&mut self, l: &Locations, now: i64) -> Result<Snapshot> {
        self.read_sources(l, now, false)
    }
    fn read_sources(&mut self, l: &Locations, now: i64, published: bool) -> Result<Snapshot> {
        self.read_scheduled(l, now, published, &Default::default(), true)
    }
    pub fn read_scheduled(
        &mut self,
        l: &Locations,
        now: i64,
        published: bool,
        settings: &crate::refresh::Settings,
        force: bool,
    ) -> Result<Snapshot> {
        let started = Instant::now();
        let export = l.config.join("active-accounts/telemetry-cache.json");
        if self.vendor_path.as_ref() != Some(&export) {
            self.vendor_cache.clear();
            self.telemetry_cache.clear();
            self.vendor_path = Some(export.clone());
        }
        let mut result = Snapshot {
            observed_at: now,
            ..Default::default()
        };
        let mut accounts: BTreeMap<String, Account> = BTreeMap::new();
        let mut assignments: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut handoffs = BTreeMap::new();
        let mut failed_ledger = false;
        let mut readable_ledgers = 0;
        let configured_alias = l.config.join("active-accounts/state.json");
        let alias_path = if configured_alias.exists() {
            configured_alias
        } else {
            l.home.join(".config/crew/active-accounts/state.json")
        };
        let active: BTreeMap<String, String> = profiles::read_bounded(&alias_path, 64 * 1024)
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_default();
        for path in &l.ledgers {
            if !path.exists() {
                continue;
            }
            let read = (|| -> Result<()> {
                let db = connect(path)?;
                let c = &db.connection;
                ensure!(
                    table(c, "account_profiles"),
                    "Crew registry schema is unavailable."
                );
                let mut stmt=c.prepare("SELECT substr(profile_id,1,65),substr(harness_type,1,32),substr(slot_label,1,81),substr(health_status,1,32),substr(routing_strategy,1,40),quota_used_pct,reset_at_ms,total_tokens_consumed,consumption_velocity_per_min,est_api_value_usd,total_vv_produced,updated_at_ms FROM account_profiles LIMIT 201")?;
                let rows = stmt
                    .query_map([], |r| {
                        Ok(Account {
                            id: r.get(0)?,
                            harness: r.get(1)?,
                            label: r.get(2)?,
                            health: r.get(3)?,
                            strategy: r.get(4)?,
                            cached_quota: r.get(5)?,
                            reset_at: r.get(6)?,
                            crew_tokens: r.get(7)?,
                            crew_velocity: r.get(8)?,
                            estimated_api_usd: r.get(9)?,
                            verified_value: r.get(10)?,
                            updated_at: r.get(11)?,
                            ..Default::default()
                        })
                    })?
                    .collect::<Vec<_>>();
                ensure!(rows.len() <= 200, "Crew has more than 200 accounts.");
                for row in rows {
                    let Ok(mut a) = row else {
                        result
                            .notices
                            .push("A malformed Crew account row was skipped.".into());
                        continue;
                    };
                    if !identifier(&a.id) || !HARNESSES.contains(&a.harness.as_str()) {
                        result
                            .notices
                            .push("An unsupported Crew account row was skipped.".into());
                        continue;
                    }
                    if !(a
                        .cached_quota
                        .is_none_or(|p| p.is_finite() && (0.0..=100.).contains(&p))
                        && a.crew_velocity.is_finite()
                        && a.crew_velocity >= 0.
                        && a.estimated_api_usd.is_none_or(|x| x.is_finite() && x >= 0.)
                        && a.verified_value.is_finite()
                        && a.verified_value >= 0.)
                    {
                        result
                            .notices
                            .push("Invalid Crew account telemetry was skipped.".into());
                        continue;
                    }
                    a.key = format!("{}:{}", a.harness, a.id);
                    a.root = root(&l.home, &a.harness, &a.id);
                    a.label = safe_text(&a.label, 80);
                    a.active = active.get(&a.harness) == Some(&a.id);
                    a.coverage = "Crew summary only".into();
                    if accounts
                        .get(&a.key)
                        .is_none_or(|old| old.updated_at < a.updated_at)
                    {
                        accounts.insert(a.key.clone(), a);
                    }
                }
                if published && telemetry::read(c, now, &mut self.telemetry_cache).is_err() {
                    result.notices.push("Crew telemetry could not be read safely. Last observations keep their original timestamps.".into());
                }
                if table(c, "session_account_assignments") {
                    let mut stmt=c.prepare("SELECT substr(profile_id,1,65),substr(harness_session_ref,1,161),active FROM session_account_assignments ORDER BY assignment_id DESC LIMIT 2001")?;
                    for row in stmt.query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, bool>(2)?,
                        ))
                    })? {
                        let (id, session, _active) = row?;
                        if !session.is_empty() {
                            assignments.entry(session).or_default().insert(id);
                        }
                    }
                }
                if table(c, "runs") {
                    let mut stmt=c.prepare("SELECT substr(account_profile_id,1,65),substr(harness_type,1,32),COUNT(*) FROM (SELECT account_profile_id,harness_type FROM runs WHERE status IN ('running','waiting_auth_handoff') LIMIT 1001) GROUP BY account_profile_id,harness_type")?;
                    for row in stmt.query_map([], |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, usize>(2)?,
                        ))
                    })? {
                        let (id, h, count) = row?;
                        if let Some(id) = id
                            && let Some(a) = accounts.get_mut(&format!("{h}:{id}"))
                        {
                            a.active_sessions = a.active_sessions.max(count);
                        }
                    }
                }
                if table(c, "account_handoffs") {
                    let mut stmt=c.prepare("SELECT substr(handoff_id,1,128),substr(COALESCE(from_profile_id,''),1,65),substr(COALESCE(to_profile_id,''),1,65),substr(reason,1,256),substr(resume_mode,1,64),substr(status,1,32),created_at_ms FROM account_handoffs ORDER BY created_at_ms DESC LIMIT 100")?;
                    for row in stmt.query_map([], |r| {
                        Ok(Handoff {
                            id: r.get(0)?,
                            from: r.get(1)?,
                            to: r.get(2)?,
                            reason: r.get(3)?,
                            resume_mode: r.get(4)?,
                            status: r.get(5)?,
                            at: r.get(6)?,
                        })
                    })? {
                        let mut h = row?;
                        h.reason = safe_text(&h.reason, 200);
                        handoffs.insert(h.id.clone(), h);
                    }
                }
                Ok(())
            })();
            if read.is_ok() {
                readable_ledgers += 1;
            }
            if read.is_err() {
                failed_ledger = true;
                result.notices.push("A Crew registry could not be read safely. Crew remains in control; retry after it finishes updating.".into());
            }
        }
        ensure!(
            !published || !failed_ledger || readable_ledgers > 0,
            "Crew registry unavailable; keep the previous snapshot."
        );
        // Installed Crew may not have registered a native CLI yet. Observe its logs without importing auth.
        for h in HARNESSES {
            let p = l.home.join(native(h));
            if p.is_dir() && !accounts.values().any(|a| a.harness == h) {
                let id = format!("{h}-local");
                let key = format!("{h}:{id}");
                accounts.insert(
                    key.clone(),
                    Account {
                        key,
                        id,
                        harness: h.into(),
                        label: format!("{h} · native"),
                        root: p,
                        health: "not registered".into(),
                        strategy: "Crew default".into(),
                        coverage: "Native logs".into(),
                        ..Default::default()
                    },
                );
            }
        }
        let mut sources = vec![];
        let mut roots: BTreeMap<(String, PathBuf), Vec<String>> = BTreeMap::new();
        let mut shared_roots: BTreeSet<(String, PathBuf)> = BTreeSet::new();
        let mut uuid_owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for a in accounts.values_mut() {
            if !matches!(
                a.harness.as_str(),
                "codex" | "claude" | "grok" | "antigravity" | "gemini"
            ) {
                continue;
            }
            let resolved = source_roots(l, a);
            if !a.root.is_dir() {
                a.health = "missing".into();
                a.coverage = "Profile directory missing".into();
                a.quota_status = "unavailable · Profile folder does not exist on disk. Click Launch CLI to recreate and sign in.".into();
            } else if resolved.is_empty() {
                a.coverage = "Usage source unavailable".into();
            } else {
                let mut any_shared = false;
                for (r, shared_alias) in resolved {
                    let entry = roots.entry((a.harness.clone(), r.clone())).or_default();
                    if shared_alias {
                        any_shared = true;
                        shared_roots.insert((a.harness.clone(), r));
                    } else if !entry.contains(&a.key) {
                        entry.push(a.key.clone());
                    }
                }
                a.coverage = if any_shared {
                    "Shared local logs".into()
                } else {
                    "Local logs".into()
                };
            }
            // Private Claude history, active sessions/*.json, and oauthAccount.accountUuid
            // provide zero-secret per-account attribution even when projects/ is shared.
            if a.harness == "claude" {
                let is_native = is_native_claude_root(&l.home, &a.root);
                if let Some(identity) = crate::quota::claude_account_identity(&a.root, is_native) {
                    uuid_owners
                        .entry(identity.account_uuid.clone())
                        .or_default()
                        .insert(a.id.clone());
                    a.account_uuid = Some(identity.account_uuid);
                    a.account_org = identity.org_name;
                }
                collect_claude_session_files(&a.root, &a.id, &mut assignments);
                if let Ok(bytes) =
                    profiles::read_bounded(&a.root.join("history.jsonl"), 8 * 1024 * 1024)
                {
                    for line in bytes.split(|b| *b == b'\n') {
                        if line.len() > 256 * 1024 {
                            continue;
                        }
                        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(line)
                            && let Some(id) = v
                                .get("sessionId")
                                .and_then(|v| v.as_str())
                                .filter(|s| s.len() <= 160)
                        {
                            assignments
                                .entry(id.into())
                                .or_default()
                                .insert(a.id.clone());
                        }
                    }
                }
            }
        }
        // Native CLI usage can exist even when Crew only lists secondary slots.
        // Include the physical source once, without inventing an account owner.
        for h in ["codex", "claude", "grok", "antigravity", "gemini"] {
            let native_account = Account {
                harness: h.into(),
                root: l.home.join(native(h)),
                ..Default::default()
            };
            for (path, _) in source_roots(l, &native_account) {
                roots.entry((h.into(), path)).or_default();
            }
        }
        for ((h, root), owners) in roots {
            let shared = shared_roots.contains(&(h.clone(), root.clone()))
                || root.starts_with(l.config.join("shared-state"))
                || root.starts_with(l.home.join(".config/crew/shared-state"));
            sources.push(Source {
                root,
                harness: h,
                accounts: if shared { vec![] } else { owners },
            });
        }
        ensure!(accounts.len() <= 400, "Too many combined Crew accounts.");
        let scan = self
            .scanner
            .scan_scheduled(&sources, now, settings, force)?;
        aggregate(
            &mut result,
            accounts,
            &scan,
            &assignments,
            &uuid_owners,
            now,
        );
        result.handoffs = handoffs.into_values().collect();
        result.handoffs.sort_by_key(|h| std::cmp::Reverse(h.at));
        result.handoffs.truncate(100);
        if !scan.partial.is_empty() {
            result.notices.push("Some history is still indexing or could not be read. Totals show observed usage; quota and routing stay with Crew.".into());
        }
        if published && export.exists() {
            match read_vendor_export(&export, now) {
                Ok(rows) => for (key, plan, limits) in rows {
                    let at = limits.first().map_or(0, |l|l.observed_at);
                    let previous = self.vendor_cache.get(&key).and_then(|(_,limits)|limits.first()).map_or(0, |l|l.observed_at);
                    if at > 0 && at >= previous { self.vendor_cache.insert(key, (plan,limits)); }
                },
                Err(_) => result.notices.push("Crew’s detailed quota export could not be read. Last known windows retain their original observation time.".into()),
            }
        }
        self.vendor_cache
            .retain(|key, _| result.accounts.iter().any(|a| &a.key == key));
        for a in &mut result.accounts {
            if published && let Some((plan, limits)) = self.vendor_cache.get(&a.key) {
                a.plan_type = plan.clone();
                if limits.first().map_or(0, |l| l.observed_at)
                    >= a.limits.first().map_or(0, |l| l.observed_at)
                {
                    a.vendor_source = "Crew telemetry export".into();
                    a.limits = limits.clone();
                }
            }
        }
        if published {
            telemetry::apply(&mut result, &mut self.telemetry_cache);
        }
        result.scan_ms = started.elapsed().as_millis() as u64;
        Ok(result)
    }
}

fn is_native_claude_root(home: &Path, account_root: &Path) -> bool {
    let native_root = home.join(".claude");
    account_root == native_root
        || fs::canonicalize(account_root)
            .ok()
            .zip(fs::canonicalize(&native_root).ok())
            .is_some_and(|(a, b)| a == b)
}

const MAX_DUPLICATE_IDENTITY_REFS: usize = 16;

fn mark_duplicate_claude_identities(accounts: &mut [Account]) {
    let mut by_uuid: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (idx, a) in accounts.iter().enumerate() {
        if a.harness == "claude"
            && let Some(uuid) = a.account_uuid.as_deref().filter(|u| !u.is_empty())
        {
            by_uuid.entry(uuid.to_string()).or_default().push(idx);
        }
    }
    for a in accounts.iter_mut() {
        a.duplicate_identity_of.clear();
    }
    for indices in by_uuid.into_values() {
        if indices.len() < 2 {
            continue;
        }
        let names: Vec<(usize, String)> = indices
            .iter()
            .map(|&idx| {
                let a = &accounts[idx];
                let name = if a.label.trim().is_empty() {
                    a.key.clone()
                } else {
                    a.label.clone()
                };
                (idx, name)
            })
            .collect();
        for &idx in &indices {
            let mut others: Vec<String> = names
                .iter()
                .filter(|(other_idx, _)| *other_idx != idx)
                .map(|(_, name)| name.clone())
                .collect();
            others.sort();
            others.dedup();
            others.truncate(MAX_DUPLICATE_IDENTITY_REFS);
            accounts[idx].duplicate_identity_of = others;
        }
    }
}

fn collect_claude_session_files(
    account_root: &Path,
    account_id: &str,
    assignments: &mut BTreeMap<String, BTreeSet<String>>,
) {
    let sessions_dir = account_root.join("sessions");
    let Ok(meta) = fs::symlink_metadata(&sessions_dir) else {
        return;
    };
    if profiles::is_link(&meta) || !meta.is_dir() {
        return;
    }
    let Ok(rd) = fs::read_dir(&sessions_dir) else {
        return;
    };
    let mut entries: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for entry in rd.take(512).flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Ok(m) = fs::symlink_metadata(&path) else {
            continue;
        };
        if profiles::is_link(&m) || !m.is_file() {
            continue;
        }
        let modified = m.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        entries.push((modified, path));
    }
    entries.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, path) in entries.into_iter().take(256) {
        if let Ok(bytes) = profiles::read_bounded(&path, 16 * 1024)
            && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some(id) = v
                .get("sessionId")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty() && s.len() <= 160)
        {
            assignments
                .entry(id.into())
                .or_default()
                .insert(account_id.to_string());
        }
    }
}

fn aggregate(
    result: &mut Snapshot,
    mut accounts: BTreeMap<String, Account>,
    scan: &crate::usage::Scan,
    assignments: &BTreeMap<String, BTreeSet<String>>,
    uuid_owners: &BTreeMap<String, BTreeSet<String>>,
    now: i64,
) {
    result.source_files = scan.files;
    result.bytes_read = scan.bytes_read;
    let mut by_account: BTreeMap<String, Vec<&Sample>> = BTreeMap::new();
    let mut by_provider: BTreeMap<String, Vec<&Sample>> = BTreeMap::new();
    let mut unattributed: BTreeMap<String, Vec<&Sample>> = BTreeMap::new();
    let mut rollups_by_account: BTreeMap<String, Vec<(i64, &crate::analytics::DailyRollup)>> =
        BTreeMap::new();
    let mut rollups_by_provider: BTreeMap<String, Vec<(i64, &crate::analytics::DailyRollup)>> =
        BTreeMap::new();
    // Each physical log is scanned once; shared history is never multiplied by account count.
    for (h, owners, s) in &scan.samples {
        by_provider.entry(h.clone()).or_default().push(s);
        let explicit = assignments
            .get(&s.session)
            .and_then(|set| if set.len() == 1 { set.first() } else { None })
            .map(|id| format!("{h}:{id}"))
            .filter(|key| accounts.contains_key(key));
        let by_uuid = if explicit.is_none() && h == "claude" {
            scan.session_account_uuids
                .get(&s.session)
                .and_then(|set| if set.len() == 1 { set.first() } else { None })
                .and_then(|uuid| uuid_owners.get(uuid))
                .and_then(|set| if set.len() == 1 { set.first() } else { None })
                .map(|id| format!("{h}:{id}"))
                .filter(|key| accounts.contains_key(key))
        } else {
            None
        };
        let uuid_blocks_fallback = h == "claude"
            && scan
                .session_account_uuids
                .get(&s.session)
                .is_some_and(|set| {
                    if set.len() > 1 {
                        return true;
                    }
                    let Some(uuid) = set.first() else {
                        return false;
                    };
                    if uuid_owners.get(uuid).is_some_and(|u| u.len() > 1) {
                        return true;
                    }
                    owners.first().is_some_and(|owner_key| {
                        accounts
                            .get(owner_key)
                            .and_then(|a| a.account_uuid.as_deref())
                            .is_some_and(|owner_uuid| owner_uuid != uuid)
                    })
                });
        let owner = explicit.or(by_uuid).or_else(|| {
            (!uuid_blocks_fallback && !assignments.contains_key(&s.session) && owners.len() == 1)
                .then(|| owners[0].clone())
        });
        if let Some(owner) = owner {
            by_account.entry(owner).or_default().push(s);
        } else {
            unattributed.entry(h.clone()).or_default().push(s);
        }
    }
    for (h, owners, day_bucket, rollup) in &scan.daily_rollups {
        rollups_by_provider
            .entry(h.clone())
            .or_default()
            .push((*day_bucket, rollup));
        if owners.len() == 1 && accounts.contains_key(&owners[0]) {
            rollups_by_account
                .entry(owners[0].clone())
                .or_default()
                .push((*day_bucket, rollup));
        }
    }
    for (h, owners, uuid, day_bucket, rollup) in &scan.daily_rollups_by_account_uuid {
        rollups_by_provider
            .entry(h.clone())
            .or_default()
            .push((*day_bucket, rollup));
        if h == "claude" {
            if let Some(set) = uuid_owners.get(uuid) {
                if set.len() == 1
                    && let Some(id) = set.first()
                {
                    let key = format!("{h}:{id}");
                    if accounts.contains_key(&key) {
                        rollups_by_account
                            .entry(key)
                            .or_default()
                            .push((*day_bucket, rollup));
                    }
                }
            } else if owners.len() == 1
                && accounts
                    .get(&owners[0])
                    .is_some_and(|a| a.account_uuid.is_none())
            {
                rollups_by_account
                    .entry(owners[0].clone())
                    .or_default()
                    .push((*day_bucket, rollup));
            }
        }
    }
    for a in accounts.values_mut() {
        a.metrics = Metrics::from_samples_and_rollups(
            by_account.get(&a.key).into_iter().flatten().copied(),
            rollups_by_account
                .get(&a.key)
                .into_iter()
                .flatten()
                .copied(),
            now,
        );
        a.metrics.observed_at = scan.refreshed_at.get(&a.harness).copied().unwrap_or(0);
        if let Some(limits) = scan.limits.get(&a.key)
            && limits.first().is_some_and(|l| {
                l.observed_at
                    > a.limits
                        .iter()
                        .filter(|l| !l.local_budget)
                        .map(|l| l.observed_at)
                        .max()
                        .unwrap_or(0)
            })
        {
            let local: Vec<_> = a
                .limits
                .iter()
                .filter(|l| l.local_budget)
                .cloned()
                .collect();
            a.limits = limits.clone();
            a.limits.extend(local);
            a.vendor_source = "Account-owned session log".into();
        }
        if scan.partial.contains(&a.harness) {
            a.coverage = "Partial local history".into();
        } else if a.coverage == "Usage source unavailable"
            && (a.metrics.tokens_7d > 0 || a.metrics.windows.y1.tokens > 0)
        {
            a.coverage = "Shared local logs".into();
        }
    }
    for h in HARNESSES {
        let count = accounts.values().filter(|a| a.harness == h).count();
        if count == 0 {
            continue;
        }
        let mut metrics = Metrics::from_samples_and_rollups(
            by_provider.get(h).into_iter().flatten().copied(),
            rollups_by_provider.get(h).into_iter().flatten().copied(),
            now,
        );
        metrics.observed_at = scan.refreshed_at.get(h).copied().unwrap_or(0);
        let unassigned =
            Metrics::from_samples(unattributed.get(h).into_iter().flatten().copied(), now)
                .tokens_24h;
        let coverage = if scan.partial.contains(h) {
            "Partial local history"
        } else if by_provider.contains_key(h) || rollups_by_provider.contains_key(h) {
            "Local session logs"
        } else {
            "No local activity observed"
        };
        result.providers.push(ProviderUsage {
            harness: h.into(),
            accounts: count,
            metrics,
            unassigned_tokens_24h: unassigned,
            coverage: coverage.into(),
        });
    }
    result.metrics = Metrics::from_samples_and_rollups(
        scan.samples.iter().map(|(_, _, s)| s),
        scan.daily_rollups.iter().map(|(_, _, d, r)| (*d, r)).chain(
            scan.daily_rollups_by_account_uuid
                .iter()
                .map(|(_, _, _, d, r)| (*d, r)),
        ),
        now,
    );
    result.metrics.observed_at = result
        .providers
        .iter()
        .map(|p| p.metrics.observed_at)
        .filter(|&t| t > 0)
        .min()
        .unwrap_or(if result.providers.is_empty() { now } else { 0 });
    result.accounts = accounts.into_values().collect();
    mark_duplicate_claude_identities(&mut result.accounts);
}

/// Optional zero-secret bridge for Crew's otherwise in-memory vendor windows.
/// All ownership decisions remain in Crew. An old export is visible as old, never freshened.
type VendorExport = Vec<(String, Option<String>, Vec<Limit>)>;
fn read_vendor_export(path: &Path, now: i64) -> Result<VendorExport> {
    no_links(path)?;
    let value: serde_json::Value =
        serde_json::from_slice(&profiles::read_bounded(path, 2 * 1024 * 1024)?)?;
    ensure!(
        value.get("schemaVersion").and_then(|v| v.as_u64()) == Some(1),
        "Unsupported Crew telemetry export."
    );
    let rows = value
        .get("accounts")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow::anyhow!("Invalid export accounts."))?;
    ensure!(rows.len() <= 200, "Too many exported accounts.");
    let mut result = vec![];
    let mut seen = BTreeSet::new();
    for row in rows {
        let id = row.get("profileId").and_then(|v| v.as_str()).unwrap_or("");
        let h = row.get("harness").and_then(|v| v.as_str()).unwrap_or("");
        ensure!(
            identifier(id) && HARNESSES.contains(&h),
            "Invalid exported identity."
        );
        let key = format!("{h}:{id}");
        ensure!(seen.insert(key.clone()), "Duplicate exported identity.");
        let at = row
            .get("observedAtMs")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        ensure!(
            at > 0 && at <= now.saturating_add(5_000),
            "Invalid export timestamp."
        );
        let windows = row
            .get("vendorLimits")
            .and_then(|v| v.as_array())
            .ok_or_else(|| anyhow::anyhow!("Invalid vendor windows."))?;
        ensure!(windows.len() <= 64, "Too many vendor windows.");
        let mut limits = vec![];
        for w in windows {
            let pct = w
                .get("usedPct")
                .and_then(|v| v.as_f64())
                .ok_or_else(|| anyhow::anyhow!("Missing quota percentage."))?;
            ensure!(
                pct.is_finite() && (0.0..=100.).contains(&pct),
                "Invalid quota percentage."
            );
            let group = w.get("group").and_then(|v| v.as_str()).unwrap_or("");
            let label = w.get("windowLabel").and_then(|v| v.as_str()).unwrap_or("");
            ensure!(
                group.len() <= 80 && label.len() <= 80,
                "Invalid quota label."
            );
            let reset = w
                .get("resetAtMs")
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_i64()
                        .filter(|t| *t > 0)
                        .ok_or_else(|| anyhow::anyhow!("Invalid reset time."))
                })
                .transpose()?;
            limits.push(Limit {
                label: safe_text(&format!("{group} · {label}"), 100),
                used_pct: pct,
                reset_at: reset,
                observed_at: at,
                local_budget: false,
                unconfirmed: false,
            });
        }
        let plan = row
            .get("planType")
            .and_then(|v| v.as_str())
            .filter(|s| s.len() <= 40 && !s.contains('@'))
            .map(|s| safe_text(s, 40));
        limits.sort_by(|a, b| b.used_pct.total_cmp(&a.used_pct));
        result.push((key, plan, limits));
    }
    Ok(result)
}

#[cfg(test)]
mod availability_tests {
    use super::*;
    #[test]
    fn process_presence_never_claims_router_health_or_matches_substrings() {
        for path in [
            "/Applications/Crew.app/Contents/MacOS/crew-tauri",
            "/usr/local/bin/crew",
            "Crew.exe",
        ] {
            assert!(is_crew_executable(Path::new(path)));
        }
        for path in [
            "/Crew/readme.txt",
            "/tmp/not-crew",
            "/bin/crew-helper",
            "/tmp/crew-tauri.backup",
        ] {
            assert!(!is_crew_executable(Path::new(path)));
        }
        assert_eq!(
            Availability {
                detected: true,
                running: Some(false)
            }
            .label(),
            "Crew detected · not running"
        );
        assert_eq!(
            Availability {
                detected: true,
                running: None
            }
            .label(),
            "Crew detected · runtime unconfirmed"
        );
        assert_eq!(
            Availability {
                detected: false,
                running: None
            }
            .label(),
            "Crew not detected"
        );
        assert!(
            !Availability {
                detected: true,
                running: Some(true)
            }
            .label()
            .contains("routing")
        );
    }

    #[test]
    fn root_prefers_single_prefixed_canonical_path_and_falls_back_only_for_legacy_auth() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let clean = home.join(".claude-fyc");
        let legacy_double = home.join(".claude-claude-fyc");
        let legacy_triple = home.join(".claude-claude-claude-fyc");
        std::fs::create_dir(&legacy_double).unwrap();
        std::fs::create_dir(&legacy_triple).unwrap();
        std::fs::write(legacy_double.join(".claude.json"), b"{}").unwrap();
        std::fs::write(
            legacy_triple.join(".claude.json"),
            br#"{"oauthAccount":{"accountUuid":"legacy-123"}}"#,
        )
        .unwrap();
        // When only a legacy triple-prefixed dir holds auth, read-only fallback finds it.
        assert_eq!(root(home, "claude", "claude-fyc"), legacy_triple);
        assert_eq!(root(home, "claude", "fyc"), legacy_triple);
        assert_eq!(root(home, "claude", "claude-claude-fyc"), legacy_triple);

        // Once the clean single-prefixed path is authenticated, it MUST win immediately.
        std::fs::create_dir(&clean).unwrap();
        std::fs::write(
            clean.join(".claude.json"),
            br#"{"oauthAccount":{"accountUuid":"clean-fyc-456"}}"#,
        )
        .unwrap();
        assert_eq!(root(home, "claude", "claude-fyc"), clean);
        assert_eq!(root(home, "claude", "fyc"), clean);
        assert_eq!(root(home, "claude", "claude-claude-fyc"), clean);

        // Without auth in any variant, ALWAYS default to the single-prefixed canonical path
        // — never double- or triple-prefix.
        assert_eq!(
            root(home, "claude", "claude-empty"),
            home.join(".claude-empty")
        );
        assert_eq!(
            root(home, "claude", "claude-claude-empty"),
            home.join(".claude-empty")
        );
        assert_eq!(
            root(home, "antigravity", "antigravity-antigravity-tablet"),
            home.join(".crew-homes/antigravity-tablet/.gemini/antigravity-cli")
        );
    }

    #[test]
    fn observer_populates_claude_identity_detects_duplicates_and_keeps_active_strict() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap().join("home");
        let config = home.join(".config/crew");
        fs::create_dir_all(config.join("active-accounts")).unwrap();
        let now = 1_800_000_000_000_i64;

        // Native Claude + two isolated Crew Claude slots sharing the SAME Anthropic accountUuid.
        let native_root = home.join(".claude");
        let iquint_root = home.join(".claude-claude-iquint");
        let fyc_root = home.join(".claude-claude-fyc");
        for p in [&native_root, &iquint_root, &fyc_root] {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(
            home.join(".claude.json"),
            r#"{"oauthAccount":{"accountUuid":"uuid-native","organizationName":"Native Org"}}"#,
        )
        .unwrap();
        fs::write(
            iquint_root.join(".claude.json"),
            r#"{"oauthAccount":{"accountUuid":"uuid-shared","organizationName":"Shared Org"}}"#,
        )
        .unwrap();
        fs::write(
            fyc_root.join(".claude.json"),
            r#"{"oauthAccount":{"accountUuid":"uuid-shared","organizationName":"Shared Org"}}"#,
        )
        .unwrap();
        // Only claude-iquint is active in state.json; stale telemetry for claude-fyc must NOT mark it active.
        fs::write(
            config.join("active-accounts/state.json"),
            r#"{"claude":"claude-iquint"}"#,
        )
        .unwrap();

        let ledger_path = config.join("ledger.db");
        let db = Connection::open(&ledger_path).unwrap();
        db.execute_batch(
            "CREATE TABLE account_profiles(
                profile_id TEXT, harness_type TEXT, slot_label TEXT, health_status TEXT,
                routing_strategy TEXT, quota_used_pct REAL, reset_at_ms INTEGER,
                total_tokens_consumed INTEGER, consumption_velocity_per_min REAL,
                est_api_value_usd REAL, total_vv_produced REAL, updated_at_ms INTEGER
            );
            CREATE TABLE account_telemetry_cache(
                profile_id TEXT, harness_type TEXT, schema_version INTEGER, observed_at_ms INTEGER, body TEXT
            );",
        )
        .unwrap();
        for (id, label) in [
            ("claude-local", "Claude Native"),
            ("claude-iquint", "Claude iQuint"),
            ("claude-fyc", "Claude FYC"),
        ] {
            db.execute(
                "INSERT INTO account_profiles VALUES (?1,'claude',?2,'healthy','least_used',10.0,?3,0,0.0,0.0,0.0,?4)",
                rusqlite::params![id, label, now + 3_600_000, now],
            )
            .unwrap();
        }
        let stale_telemetry = serde_json::json!({
            "harness": "claude",
            "profileId": "claude-fyc",
            "dataSource": "provider_rate_limits",
            "quotaStatus": "stale",
            "quotaObservedAtMs": now - 600_000,
            "planType": "max",
            "vendorUnitSummary": "Claude windows",
            "vendorLimits": [{"group": "Weekly", "windowLabel": "All models", "usedPct": 5.0, "resetAtMs": now + 3_600_000}],
            "tokens1m": 0, "tokensPrev1m": 0, "tokens1h": 0, "tokensPrev1h": 0,
            "tokens5h": 0, "tokensPrev5h": 0, "tokens24h": 0, "tokensPrev24h": 0,
            "tokens7d": 0, "dailyBurn7d": [0, 0, 0, 0, 0, 0, 0], "minuteBurn1h": vec![0; 60],
            "fiveHourAnalysis": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "reasoning": 0,
                "turns": 0, "sessions": 0, "estimatedApiUsd": 0.0, "cacheSavingsUsd": 0.0, "models": []},
            "burnTokensPerSec": 0.0, "burnVelocityTokensPerMin": 0.0, "estApiValue7dUsd": 0.0,
            "lastActivityAtMs": null, "observedAtMs": now - 600_000
        });
        db.execute(
            "INSERT INTO account_telemetry_cache VALUES ('claude-fyc','claude',1,?1,?2)",
            rusqlite::params![now - 600_000, stale_telemetry.to_string()],
        )
        .unwrap();
        drop(db);

        let locs = Locations::new(home, config);
        let mut observer = Observer::default();
        let snap = observer.read(&locs, now).unwrap();

        let by_id = |id: &str| snap.accounts.iter().find(|a| a.id == id).unwrap();
        let native = by_id("claude-local");
        let iquint = by_id("claude-iquint");
        let fyc = by_id("claude-fyc");

        assert_eq!(native.account_uuid.as_deref(), Some("uuid-native"));
        assert_eq!(native.account_org.as_deref(), Some("Native Org"));
        assert!(native.duplicate_identity_of.is_empty());
        assert!(!native.active);

        assert_eq!(iquint.account_uuid.as_deref(), Some("uuid-shared"));
        assert_eq!(iquint.account_org.as_deref(), Some("Shared Org"));
        assert_eq!(iquint.duplicate_identity_of, vec!["Claude FYC".to_string()]);
        assert!(iquint.active);

        assert_eq!(fyc.account_uuid.as_deref(), Some("uuid-shared"));
        assert_eq!(fyc.account_org.as_deref(), Some("Shared Org"));
        assert_eq!(fyc.duplicate_identity_of, vec!["Claude iQuint".to_string()]);
        assert!(!fyc.active);
    }

    #[test]
    fn standalone_observer_populates_claude_identity_and_detects_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::Store::open(dir.path().join("store")).unwrap();
        let now = 1_800_000_000_000_i64;
        for id in ["alpha", "beta", "gamma"] {
            store.add(crate::model::Provider::Claude, id, None).unwrap();
        }
        let alpha_root = store.root.join("profiles/alpha");
        let beta_root = store.root.join("profiles/beta");
        let gamma_root = store.root.join("profiles/gamma");
        fs::write(
            alpha_root.join(".claude.json"),
            r#"{"oauthAccount":{"accountUuid":"uuid-dup","organizationName":"Org Dup"}}"#,
        )
        .unwrap();
        fs::write(
            beta_root.join(".claude.json"),
            r#"{"oauthAccount":{"accountUuid":"uuid-dup","organizationName":"Org Dup"}}"#,
        )
        .unwrap();
        fs::write(
            gamma_root.join(".claude.json"),
            r#"{"oauthAccount":{"accountUuid":"uuid-unique","organizationName":"Org Unique"}}"#,
        )
        .unwrap();

        let snap = Observer::default().standalone(&store, now).unwrap();
        let by_id = |id: &str| snap.accounts.iter().find(|a| a.id == id).unwrap();
        assert_eq!(by_id("alpha").account_uuid.as_deref(), Some("uuid-dup"));
        assert_eq!(by_id("alpha").account_org.as_deref(), Some("Org Dup"));
        assert_eq!(
            by_id("alpha").duplicate_identity_of,
            vec!["beta".to_string()]
        );
        assert_eq!(
            by_id("beta").duplicate_identity_of,
            vec!["alpha".to_string()]
        );
        assert_eq!(by_id("gamma").account_uuid.as_deref(), Some("uuid-unique"));
        assert!(by_id("gamma").duplicate_identity_of.is_empty());
    }

    #[test]
    fn missing_crew_profile_directory_marks_account_missing_with_launch_recovery_hint() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let cfg = home.join(".config/crew");
        fs::create_dir_all(&cfg).unwrap();
        fs::create_dir_all(home.join(".claude")).unwrap();

        let db = rusqlite::Connection::open(cfg.join("ledger.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE account_profiles(
                profile_id TEXT, harness_type TEXT, slot_label TEXT, health_status TEXT,
                routing_strategy TEXT, quota_used_pct REAL, reset_at_ms INTEGER,
                total_tokens_consumed INTEGER, consumption_velocity_per_min REAL,
                est_api_value_usd REAL, total_vv_produced REAL, updated_at_ms INTEGER
            );",
        )
        .unwrap();
        let now = 1_800_000_000_000_i64;
        db.execute(
            "INSERT INTO account_profiles VALUES (?1,'claude',?2,'healthy','least_used',10.0,?3,0,0.0,0.0,0.0,?4)",
            rusqlite::params!["claude-local", "Claude Local", now + 3_600_000, now],
        )
        .unwrap();
        db.execute(
            "INSERT INTO account_profiles VALUES (?1,'claude',?2,'healthy','least_used',10.0,?3,0,0.0,0.0,0.0,?4)",
            rusqlite::params!["claude-fyc", "Claude FYC", now + 3_600_000, now],
        )
        .unwrap();
        drop(db);

        let locations = Locations::new(home.clone(), cfg);
        let snap = Observer::default().read(&locations, now).unwrap();
        let local = snap
            .accounts
            .iter()
            .find(|a| a.id == "claude-local")
            .unwrap();
        let fyc = snap.accounts.iter().find(|a| a.id == "claude-fyc").unwrap();
        assert_eq!(local.health, "healthy");
        assert_eq!(fyc.health, "missing");
        assert_eq!(fyc.coverage, "Profile directory missing");
        assert!(fyc.quota_status.contains("does not exist"));
        assert!(fyc.quota_status.contains("Launch CLI"));
    }

    #[test]
    fn aggregate_includes_claude_uuid_cold_rollups_in_fleet_metrics_without_double_counting() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let claude_root = home.join(".claude");
        let codex_root = home.join(".codex");
        fs::create_dir_all(claude_root.join("projects/p1")).unwrap();
        fs::create_dir_all(codex_root.join("sessions/2026/11/20")).unwrap();
        let now = 1_800_000_000_000_i64;
        let cold_15d = chrono::DateTime::from_timestamp_millis(now - 15 * crate::analytics::DAY)
            .unwrap()
            .to_rfc3339();
        let cold_45d = chrono::DateTime::from_timestamp_millis(now - 45 * crate::analytics::DAY)
            .unwrap()
            .to_rfc3339();
        let cold_180d = chrono::DateTime::from_timestamp_millis(now - 180 * crate::analytics::DAY)
            .unwrap()
            .to_rfc3339();

        fs::write(
            home.join(".claude.json"),
            r#"{"oauthAccount":{"accountUuid":"uuid-fleet-claude"}}"#,
        )
        .unwrap();
        // Claude cold JSONL lines tagged with accountUuid -> routed into `daily_rollups_by_account_uuid`.
        fs::write(
            claude_root.join("projects/p1/cold-claude.jsonl"),
            format!(
                "{}\n{}\n{}\n{}\n",
                serde_json::json!({"type":"system","sessionId":"s-c1","accountUuid":"uuid-fleet-claude"}),
                serde_json::json!({"timestamp":cold_15d,"sessionId":"s-c1","message":{"id":"mc-15","model":"claude-sonnet-5-5","usage":{"input_tokens":3000,"output_tokens":1000,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
                serde_json::json!({"timestamp":cold_45d,"sessionId":"s-c1","message":{"id":"mc-45","model":"claude-sonnet-5-5","usage":{"input_tokens":5000,"output_tokens":1000,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
                serde_json::json!({"timestamp":cold_180d,"sessionId":"s-c1","message":{"id":"mc-180","model":"claude-sonnet-5-5","usage":{"input_tokens":8000,"output_tokens":2000,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
            ),
        )
        .unwrap();
        // Codex cold JSONL lines -> routed into ordinary `daily_rollups`.
        fs::write(
            codex_root.join("sessions/2026/11/20/rollout-cold.jsonl"),
            format!(
                "{}\n{}\n",
                serde_json::json!({"timestamp":cold_15d,"type":"turn_context","payload":{"model":"gpt-6-astra"}}),
                serde_json::json!({"timestamp":cold_15d,"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":2000,"output_tokens":500,"cached_input_tokens":0,"reasoning_output_tokens":0}}}}),
            ),
        )
        .unwrap();

        let cfg = home.join(".config/crew");
        fs::create_dir_all(&cfg).unwrap();
        let db = rusqlite::Connection::open(cfg.join("ledger.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE account_profiles(
                profile_id TEXT, harness_type TEXT, slot_label TEXT, health_status TEXT,
                routing_strategy TEXT, quota_used_pct REAL, reset_at_ms INTEGER,
                total_tokens_consumed INTEGER, consumption_velocity_per_min REAL,
                est_api_value_usd REAL, total_vv_produced REAL, updated_at_ms INTEGER
            );",
        )
        .unwrap();
        for (id, harness, label) in [
            ("claude-local", "claude", "Claude Native"),
            ("codex-local", "codex", "Codex Native"),
        ] {
            db.execute(
                "INSERT INTO account_profiles VALUES (?1,?2,?3,'healthy','least_used',10.0,?4,0,0.0,0.0,0.0,?5)",
                rusqlite::params![id, harness, label, now + 3_600_000, now],
            )
            .unwrap();
        }
        drop(db);

        let locations = Locations::new(home, cfg);
        let snap = Observer::default().read(&locations, now).unwrap();

        for tf in [
            crate::analytics::Timeframe::Days30,
            crate::analytics::Timeframe::Days90,
            crate::analytics::Timeframe::Year1,
        ] {
            let provider_sum: u64 = snap
                .providers
                .iter()
                .map(|p| p.metrics.window(tf).tokens)
                .sum();
            assert_eq!(
                snap.metrics.window(tf).tokens,
                provider_sum,
                "fleet {tf} tokens must equal sum of provider {tf} tokens without omitting Claude UUID rollups or double-counting"
            );
        }
        assert_eq!(
            snap.metrics
                .window(crate::analytics::Timeframe::Days30)
                .tokens,
            4_000 + 2_500
        );
        assert_eq!(
            snap.metrics
                .window(crate::analytics::Timeframe::Days90)
                .tokens,
            4_000 + 6_000 + 2_500
        );
        assert_eq!(
            snap.metrics
                .window(crate::analytics::Timeframe::Year1)
                .tokens,
            4_000 + 6_000 + 10_000 + 2_500
        );
    }
}
