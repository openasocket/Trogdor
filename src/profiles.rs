use crate::model::{Account, Provider, validate_id};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub fn default_data_dir() -> Result<PathBuf> {
    directories_next::ProjectDirs::from("dev", "Trogdor", "Trogdor")
        .map(|d| d.data_local_dir().to_path_buf())
        .context("Cannot find your application data directory. Pass --data-dir.")
}
/// A copyable command for the user's POSIX shell or Windows PowerShell.
pub fn cli_command(binary: &Path, root: &Path, args: &[&str]) -> String {
    let quote = |s: &str| {
        if cfg!(windows) {
            format!("'{}'", s.replace('\'', "''"))
        } else {
            format!("'{}'", s.replace('\'', "'\\''"))
        }
    };
    format!(
        "{}{} --standalone --data-dir {} {}",
        if cfg!(windows) { "& " } else { "" },
        quote(&binary.to_string_lossy()),
        quote(&root.to_string_lossy()),
        args.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ")
    )
}
/// Reject symlinks in `path` or any non-system-alias ancestor component.
/// On macOS, `/var`, `/tmp`, and `/etc` are OS-managed symlinks into `/private/*`; allow those exact top-level aliases.
pub(crate) fn reject_symlink_ancestors(path: &Path, label: &str) -> Result<()> {
    let mut acc = PathBuf::new();
    for comp in path.components() {
        acc.push(comp);
        if acc.as_os_str() == "/" {
            continue;
        }
        #[cfg(target_os = "macos")]
        if matches!(acc.to_str(), Some("/tmp" | "/var" | "/etc")) {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(&acc) {
            ensure!(
                !is_link(&meta),
                "{label} must not traverse a symlinked directory."
            );
        }
    }
    Ok(())
}

pub fn private_dir(path: &Path) -> Result<()> {
    // Same ancestor rule as the updater: macOS `/tmp`, `/var`, and `/etc` are
    // the OS aliases into `/private/*`. Any other symlink still fails closed.
    reject_symlink_ancestors(path, "Profile storage")?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    ensure!(
        !is_link(&fs::symlink_metadata(path)?),
        "Profile storage must not be a symbolic link."
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
pub fn is_link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_type().is_symlink() || m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}
pub fn profile_dir(data: &Path, account: &Account) -> Result<PathBuf> {
    validate_id(&account.id)?;
    let profiles = data.join("profiles");
    private_dir(&profiles)?;
    let root = profiles.join(&account.id);
    private_dir(&root)?;
    Ok(root)
}
pub fn configure(cmd: &mut Command, data: &Path, account: &Account) -> Result<()> {
    let root = profile_dir(data, account)?;
    // Inherited API keys must not silently override the selected subscription.
    for key in [
        "OPENAI_API_KEY",
        "OPENAI_BASE_URL",
        "CODEX_API_KEY",
        "OPENAI_ORG_ID",
        "OPENAI_PROJECT_ID",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_CUSTOM_HEADERS",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "NODE_OPTIONS",
        "NODE_PATH",
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
    ] {
        cmd.env_remove(key);
    }
    scrub_environment(cmd);
    cmd.env(account.provider.config_env(), &root);
    if account.provider == Provider::Antigravity {
        ensure_isolated_keychain(&root, None)?;
        cmd.env("USERPROFILE", &root)
            .env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1")
            .env("AGY_CONFIG_DIR", root.join(".gemini/config"))
            .env(
                "ANTIGRAVITY_APP_DATA_DIR",
                root.join(".gemini/antigravity-cli"),
            );
    }
    Ok(())
}

/// On macOS, ensure an isolated, unlocked, non-expiring empty keychain exists at
/// `<profile_home>/Library/Keychains/login.keychain-db` so child processes spawned
/// under an overridden `HOME` never hit `errSecNoDefaultKeychain` (-25307) or pop
/// a blocking SecurityAgent modal.
///
/// Never symlinks to or modifies the user's real `~/Library/Keychains`, and fails
/// closed if any ancestor or keychain path is a symlink or if `profile_home`
/// resolves to the real OS home directory (or `native_home`).
#[cfg(target_os = "macos")]
pub fn ensure_isolated_keychain(profile_home: &Path, native_home: Option<&Path>) -> Result<()> {
    use fs2::FileExt;
    use std::ffi::OsStr;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    reject_symlink_ancestors(profile_home, "Isolated keychain home")?;
    let home_meta = fs::symlink_metadata(profile_home).with_context(|| {
        format!(
            "Isolated profile home is missing: {}",
            profile_home.display()
        )
    })?;
    ensure!(
        !is_link(&home_meta) && home_meta.is_dir(),
        "Isolated profile home must be a real directory, not a symbolic link."
    );
    let home_canon = profile_home.canonicalize()?;

    // Defense in depth: never touch the real OS home directory or native home.
    if let Some(os_home) = crate::shim::os_home_dir().and_then(|h| h.canonicalize().ok()) {
        ensure!(
            home_canon != os_home,
            "Refusing to bootstrap an isolated keychain inside the real OS home directory."
        );
    }
    if let Some(native) = native_home.and_then(|h| h.canonicalize().ok()) {
        ensure!(
            home_canon != native,
            "Refusing to bootstrap an isolated keychain inside the native home directory."
        );
    }

    let library_dir = home_canon.join("Library");
    let keychains_dir = library_dir.join("Keychains");
    let keychain_path = keychains_dir.join("login.keychain-db");

    // Reject symlinks anywhere along `<profile_home>/Library/Keychains/login.keychain-db`
    // before creating or mutating anything.
    reject_symlink_ancestors(&keychain_path, "Isolated keychain storage")?;
    if let Ok(meta) = fs::symlink_metadata(&keychain_path) {
        ensure!(
            !is_link(&meta) && meta.is_file(),
            "Isolated keychain must be a regular file, not a symbolic link."
        );
    }

    // Fast path: if already created as a regular file inside a 0700 non-symlink
    // Keychains directory, unlocked, and configured with no lock-on-sleep/timeout,
    // skip spawning `/usr/bin/security` entirely (keeps shim hot path sub-ms).
    if is_isolated_keychain_ready(&keychains_dir, &keychain_path) {
        let _ = fs::set_permissions(&keychain_path, fs::Permissions::from_mode(0o600));
        return Ok(());
    }

    // Create `<profile_home>/Library/Keychains` with `0700` and symlink rejection.
    private_dir(&keychains_dir)?;
    let lib_meta = fs::symlink_metadata(&library_dir)?;
    ensure!(
        !is_link(&lib_meta) && lib_meta.is_dir(),
        "Isolated Library directory must not be a symbolic link."
    );

    // Serialize concurrent launches of the same profile via a non-symlink lock file.
    let lock_path = keychains_dir.join(".trogdor-keychain.lock");
    let lock_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&lock_path)
        .with_context(|| format!("Could not open keychain lock file {}", lock_path.display()))?;
    let lock_meta = lock_file.metadata()?;
    ensure!(
        !is_link(&lock_meta) && lock_meta.is_file(),
        "Isolated keychain lock must be a regular file."
    );
    lock_file
        .lock_exclusive()
        .context("Could not lock isolated keychain bootstrap.")?;

    // Double-check after acquiring the lock (another process may have completed setup).
    reject_symlink_ancestors(&keychain_path, "Isolated keychain storage")?;
    if let Ok(meta) = fs::symlink_metadata(&keychain_path) {
        ensure!(
            !is_link(&meta) && meta.is_file(),
            "Isolated keychain must be a regular file, not a symbolic link."
        );
    }
    if is_isolated_keychain_ready(&keychains_dir, &keychain_path) {
        let _ = fs::set_permissions(&keychain_path, fs::Permissions::from_mode(0o600));
        return Ok(());
    }

    let kc_arg = keychain_path.as_os_str();
    if fs::symlink_metadata(&keychain_path).is_err() {
        let out = run_isolated_security(
            &home_canon,
            &[
                OsStr::new("create-keychain"),
                OsStr::new("-p"),
                OsStr::new(""),
                kc_arg,
            ],
        )?;
        // Handle benign concurrent creation (errSecDuplicateKeychain = 48) only if the file
        // now exists as a regular non-symlink file.
        if !out.status.success() && fs::symlink_metadata(&keychain_path).is_err() {
            bail!(
                "Could not create isolated macOS keychain ({}): {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    }

    let kc_meta = fs::symlink_metadata(&keychain_path)
        .context("Isolated macOS keychain file was not created.")?;
    ensure!(
        !is_link(&kc_meta) && kc_meta.is_file(),
        "Isolated macOS keychain must be a regular file, not a symbolic link."
    );
    fs::set_permissions(&keychain_path, fs::Permissions::from_mode(0o600))?;

    // Register in the isolated HOME's user domain search list & default keychain.
    let list_out = run_isolated_security(
        &home_canon,
        &[
            OsStr::new("list-keychains"),
            OsStr::new("-d"),
            OsStr::new("user"),
            OsStr::new("-s"),
            kc_arg,
        ],
    )?;
    ensure!(
        list_out.status.success(),
        "Could not configure isolated macOS keychain search list ({}): {}",
        list_out.status,
        String::from_utf8_lossy(&list_out.stderr).trim()
    );

    let default_out = run_isolated_security(
        &home_canon,
        &[
            OsStr::new("default-keychain"),
            OsStr::new("-d"),
            OsStr::new("user"),
            OsStr::new("-s"),
            kc_arg,
        ],
    )?;
    ensure!(
        default_out.status.success(),
        "Could not set isolated macOS default keychain ({}): {}",
        default_out.status,
        String::from_utf8_lossy(&default_out.stderr).trim()
    );

    // Ensure unlocked. On macOS, `security unlock-keychain -p "" .../login.keychain-db`
    // unlocks `login.keychain-db` itself even when returning exit code 51 (because securityd
    // also tries to unlock the user's Local Items keychain with the empty passphrase).
    // Verify the actual unlock state via Security.framework (`kSecUnlockStateStatus`).
    if !isolated_keychain_unlocked(&keychain_path) {
        let unlock_out = run_isolated_security(
            &home_canon,
            &[
                OsStr::new("unlock-keychain"),
                OsStr::new("-p"),
                OsStr::new(""),
                kc_arg,
            ],
        )?;
        ensure!(
            isolated_keychain_unlocked(&keychain_path),
            "Could not unlock isolated macOS keychain ({}): {}",
            unlock_out.status,
            String::from_utf8_lossy(&unlock_out.stderr).trim()
        );
    }

    // Disable lock-on-sleep and auto-lock timeout so headless/background children never prompt.
    let settings_out =
        run_isolated_security(&home_canon, &[OsStr::new("set-keychain-settings"), kc_arg])?;
    ensure!(
        settings_out.status.success(),
        "Could not configure isolated macOS keychain settings ({}): {}",
        settings_out.status,
        String::from_utf8_lossy(&settings_out.stderr).trim()
    );

    fs::set_permissions(&keychain_path, fs::Permissions::from_mode(0o600))?;
    ensure!(
        is_isolated_keychain_ready(&keychains_dir, &keychain_path),
        "Isolated macOS keychain is not unlocked and non-expiring after bootstrap."
    );
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn ensure_isolated_keychain(_profile_home: &Path, _native_home: Option<&Path>) -> Result<()> {
    Ok(())
}

#[cfg(target_os = "macos")]
fn run_isolated_security(
    home_canon: &Path,
    args: &[&std::ffi::OsStr],
) -> Result<std::process::Output> {
    use std::process::Stdio;
    Command::new("/usr/bin/security")
        .env_clear()
        .env("HOME", home_canon)
        .env("USERPROFILE", home_canon)
        .env("PATH", "/usr/bin:/bin")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("Could not execute /usr/bin/security to initialize isolated keychain.")
}

#[cfg(target_os = "macos")]
fn isolated_keychain_unlocked(keychain_path: &Path) -> bool {
    inspect_macos_keychain(keychain_path).is_some_and(|(unlocked, _)| unlocked)
}

#[cfg(target_os = "macos")]
fn is_isolated_keychain_ready(keychains_dir: &Path, keychain_path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Ok(dir_meta) = fs::symlink_metadata(keychains_dir) else {
        return false;
    };
    if is_link(&dir_meta) || !dir_meta.is_dir() || (dir_meta.permissions().mode() & 0o777) != 0o700
    {
        return false;
    }
    let Ok(kc_meta) = fs::symlink_metadata(keychain_path) else {
        return false;
    };
    if is_link(&kc_meta) || !kc_meta.is_file() || kc_meta.len() == 0 {
        return false;
    }
    inspect_macos_keychain(keychain_path)
        .is_some_and(|(unlocked, no_sleep_no_timeout)| unlocked && no_sleep_no_timeout)
}

#[cfg(target_os = "macos")]
fn inspect_macos_keychain(keychain_path: &Path) -> Option<(bool, bool)> {
    use std::ffi::{CString, c_void};
    use std::os::unix::ffi::OsStrExt;

    const K_SEC_UNLOCK_STATE_STATUS: u32 = 1;
    const SEC_KEYCHAIN_SETTINGS_VERS1: u32 = 1;

    #[repr(C)]
    struct SecKeychainSettings {
        version: u32,
        lock_on_sleep: u8,
        use_lock_interval: u8,
        lock_interval: u32,
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainOpen(path_name: *const libc::c_char, keychain: *mut *mut c_void) -> i32;
        fn SecKeychainGetStatus(keychain: *mut c_void, status: *mut u32) -> i32;
        fn SecKeychainCopySettings(
            keychain: *mut c_void,
            settings: *mut SecKeychainSettings,
        ) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    struct KeychainRef(*mut c_void);
    impl Drop for KeychainRef {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    let c_path = CString::new(keychain_path.as_os_str().as_bytes()).ok()?;
    let mut raw_ref: *mut c_void = std::ptr::null_mut();
    let rc = unsafe { SecKeychainOpen(c_path.as_ptr(), &mut raw_ref) };
    if rc != 0 || raw_ref.is_null() {
        return None;
    }
    let kc = KeychainRef(raw_ref);

    let mut status: u32 = 0;
    if unsafe { SecKeychainGetStatus(kc.0, &mut status) } != 0 {
        return None;
    }
    let unlocked = (status & K_SEC_UNLOCK_STATE_STATUS) != 0;
    if !unlocked {
        return Some((false, false));
    }

    let mut settings = SecKeychainSettings {
        version: SEC_KEYCHAIN_SETTINGS_VERS1,
        lock_on_sleep: 1,
        use_lock_interval: 0,
        lock_interval: 0,
    };
    // Note: macOS SecKeychainCopySettings sets `lock_on_sleep` and `lock_interval`
    // (using `INT_MAX` for no timeout) and does not overwrite `use_lock_interval`.
    let settings_ok = unsafe { SecKeychainCopySettings(kc.0, &mut settings) } == 0
        && settings.lock_on_sleep == 0
        && settings.lock_interval == i32::MAX as u32;
    Some((true, settings_ok))
}
pub fn executable(provider: Provider) -> Result<PathBuf> {
    let name = if provider == Provider::Antigravity {
        "agy"
    } else {
        provider.as_str()
    };
    executable_named(name)
}
pub fn executable_named(name: &str) -> Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let names: Vec<String> = if cfg!(windows) {
        vec![format!("{name}.exe")]
    } else {
        vec![name.into()]
    };
    let mut dirs: Vec<_> = std::env::split_paths(&path).collect();
    if let Some(home) = directories_next::BaseDirs::new() {
        dirs.extend([
            home.home_dir().join(".local/bin"),
            home.home_dir().join(".cargo/bin"),
            home.home_dir().join(".grok/bin"),
        ]);
    }
    #[cfg(target_os = "windows")]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("Microsoft/WinGet/Links"));
    }
    #[cfg(unix)]
    dirs.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    #[cfg(target_os = "linux")]
    dirs.push(PathBuf::from("/snap/bin"));
    let shims_lex = directories_next::BaseDirs::new().map(|b| crate::shim::shims_dir(b.home_dir()));
    let shims_canon = shims_lex.as_deref().and_then(|p| p.canonicalize().ok());
    let self_exe_canon = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    for dir in dirs {
        if !dir.is_absolute() {
            continue;
        }
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let Ok(meta) = fs::metadata(&candidate) else {
                        continue;
                    };
                    if meta.permissions().mode() & 0o111 == 0 {
                        continue;
                    }
                }
                if crate::shim::is_shim_candidate(
                    &candidate,
                    shims_lex.as_deref(),
                    shims_canon.as_deref(),
                    self_exe_canon.as_deref(),
                ) {
                    continue;
                }
                return Ok(candidate);
            }
        }
    }
    bail!(
        "{} is not installed or not on PATH. Install its native CLI (Windows requires a native .exe, not a .cmd shim), then try again.",
        name
    )
}
/// Open regular local data without following the final link or blocking on a FIFO.
pub fn read_file(path: &Path) -> Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && !is_link(&metadata),
        "Usage must be a regular file."
    );
    Ok(file)
}

pub fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    read_file(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        "File exceeds the supported size. Nothing was truncated."
    );
    Ok(bytes)
}

pub fn write_private_new(path: &Path, bytes: &[u8]) -> Result<()> {
    write_private_new_mode(path, bytes, 0o600)
}

pub fn write_private_new_exec(path: &Path, bytes: &[u8]) -> Result<()> {
    write_private_new_mode(path, bytes, 0o700)
}

fn write_private_new_mode(path: &Path, bytes: &[u8], _mode: u32) -> Result<()> {
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(_mode);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

/// Proxy and CA bundle override variables that can poison isolated launches
/// (e.g. when inherited from a dead ephemeral Antigravity sandbox proxy).
pub(crate) const PROXY_AND_CA_ENV_VARS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "FTP_PROXY",
    "GRPC_PROXY_EXP",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
    "AWS_CA_BUNDLE",
    "GIT_SSL_CAINFO",
    "GRPC_DEFAULT_SSL_ROOTS_FILE_PATH",
    "NODE_EXTRA_CA_CERTS",
    "PIP_CERT",
    "NPM_CONFIG_CAFILE",
];

/// Exact POSIX variable names (including lowercase proxy/npm variants) removed on child
/// commands and `unset` in launched shell wrappers so an already-running Terminal.app
/// cannot re-inject dead proxy or CA overrides.
pub(crate) const SHELL_UNSET_PROXY_AND_CA_VARS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "http_proxy",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "FTP_PROXY",
    "ftp_proxy",
    "GRPC_PROXY_EXP",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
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

/// Selectors and injected auth from the launcher cannot override the pinned profile.
fn is_scrubbed_env_var(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.ends_with("_API_KEY")
        || upper.ends_with("_TOKEN")
        || [
            "OPENAI_",
            "ANTHROPIC_",
            "CLAUDE_CODE_",
            "CODEX_",
            "GEMINI_",
            "AGY_",
            "ANTIGRAVITY_",
            "GOOGLE_",
            "GROK_",
            "XAI_",
            "COPILOT_",
        ]
        .iter()
        .any(|p| upper.starts_with(p))
        || [
            "OPENAI_BASE_URL",
            "CLAUDE_CONFIG_DIR",
            "NODE_OPTIONS",
            "NODE_PATH",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
            "DYLD_LIBRARY_PATH",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
        ]
        .contains(&upper.as_str())
        || PROXY_AND_CA_ENV_VARS.contains(&upper.as_str())
}

pub fn scrub_environment(command: &mut Command) {
    for key in SHELL_UNSET_PROXY_AND_CA_VARS {
        command.env_remove(key);
    }
    for (key, _) in std::env::vars_os() {
        let Some(name) = key.to_str() else { continue };
        if is_scrubbed_env_var(name) {
            command.env_remove(key);
        }
    }
}
pub fn config_dir(root: &Path, provider: Provider) -> PathBuf {
    if provider == Provider::Antigravity {
        root.join(".gemini/antigravity-cli")
    } else {
        root.to_path_buf()
    }
}

#[cfg(all(test, target_os = "macos"))]
mod macos_keychain_tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::Stdio;

    fn security_output(home: &Path, args: &[&str]) -> std::process::Output {
        Command::new("/usr/bin/security")
            .env_clear()
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env("PATH", "/usr/bin:/bin")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    #[test]
    fn isolated_keychain_bootstraps_idempotently_and_recovers_from_lock() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let fake_native = root.join("native-home");
        let profile_home = root.join("crew-home-agy");
        fs::create_dir_all(&fake_native).unwrap();
        fs::create_dir_all(&profile_home).unwrap();

        ensure_isolated_keychain(&profile_home, Some(&fake_native)).unwrap();

        let keychains_dir = profile_home.join("Library/Keychains");
        let kc_path = keychains_dir.join("login.keychain-db");
        let dir_meta = fs::symlink_metadata(&keychains_dir).unwrap();
        assert!(!is_link(&dir_meta) && dir_meta.is_dir());
        assert_eq!(dir_meta.permissions().mode() & 0o777, 0o700);

        let kc_meta = fs::symlink_metadata(&kc_path).unwrap();
        assert!(!is_link(&kc_meta) && kc_meta.is_file() && kc_meta.len() > 0);
        assert_eq!(kc_meta.permissions().mode() & 0o777, 0o600);

        // Native home must never be touched.
        assert!(!fake_native.join("Library/Keychains").exists());

        // Child process under HOME=<profile_home> resolves the isolated default keychain.
        let def_out = security_output(&profile_home, &["default-keychain", "-d", "user"]);
        assert!(def_out.status.success(), "{:?}", def_out);
        let def_stdout = String::from_utf8_lossy(&def_out.stdout);
        assert!(
            def_stdout.contains(&kc_path.to_string_lossy().into_owned()),
            "expected isolated default keychain path {}, got: {}",
            kc_path.display(),
            def_stdout
        );

        let list_out = security_output(&profile_home, &["list-keychains", "-d", "user"]);
        assert!(list_out.status.success(), "{:?}", list_out);
        assert!(
            String::from_utf8_lossy(&list_out.stdout)
                .contains(&kc_path.to_string_lossy().into_owned())
        );

        // Keychain is unlocked and configured with no-sleep / no-timeout.
        assert_eq!(inspect_macos_keychain(&kc_path), Some((true, true)));

        // Child process can write & read a credential using the default keychain without prompting.
        let add = security_output(
            &profile_home,
            &[
                "add-generic-password",
                "-s",
                "trogdor.test.isolated",
                "-a",
                "probe",
                "-w",
                "isolated-ok",
            ],
        );
        assert!(add.status.success(), "add failed: {:?}", add);

        // Idempotent second call must preserve stored items and stay ready.
        ensure_isolated_keychain(&profile_home, Some(&fake_native)).unwrap();
        let find = security_output(
            &profile_home,
            &[
                "find-generic-password",
                "-s",
                "trogdor.test.isolated",
                "-a",
                "probe",
                "-w",
            ],
        );
        assert!(find.status.success(), "find failed: {:?}", find);
        assert_eq!(String::from_utf8_lossy(&find.stdout).trim(), "isolated-ok");

        // Simulating a locked keychain (e.g. after reboot): re-bootstrapping unlocks it cleanly.
        let lock = security_output(&profile_home, &["lock-keychain", kc_path.to_str().unwrap()]);
        assert!(lock.status.success(), "lock failed: {:?}", lock);
        assert!(!isolated_keychain_unlocked(&kc_path));

        ensure_isolated_keychain(&profile_home, Some(&fake_native)).unwrap();
        assert_eq!(inspect_macos_keychain(&kc_path), Some((true, true)));
        let find_after = security_output(
            &profile_home,
            &[
                "find-generic-password",
                "-s",
                "trogdor.test.isolated",
                "-a",
                "probe",
                "-w",
            ],
        );
        assert!(
            find_after.status.success(),
            "find after unlock failed: {:?}",
            find_after
        );
        assert_eq!(
            String::from_utf8_lossy(&find_after.stdout).trim(),
            "isolated-ok"
        );
    }

    #[test]
    fn isolated_keychain_rejects_native_home_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("external-target");
        fs::create_dir_all(&target).unwrap();

        // Refuses real OS home.
        if let Some(real_os_home) = crate::shim::os_home_dir() {
            assert!(ensure_isolated_keychain(&real_os_home, None).is_err());
        }

        // Refuses explicit native_home.
        let fake_native = root.join("native");
        fs::create_dir_all(&fake_native).unwrap();
        assert!(ensure_isolated_keychain(&fake_native, Some(&fake_native)).is_err());
        assert!(!fake_native.join("Library").exists());

        // Refuses symlinked profile_home.
        let sym_home = root.join("sym-home");
        symlink(&target, &sym_home).unwrap();
        assert!(ensure_isolated_keychain(&sym_home, None).is_err());

        // Refuses symlinked Library directory.
        let sym_lib_home = root.join("sym-lib-home");
        fs::create_dir_all(&sym_lib_home).unwrap();
        symlink(&target, sym_lib_home.join("Library")).unwrap();
        assert!(ensure_isolated_keychain(&sym_lib_home, None).is_err());

        // Refuses symlinked Library/Keychains directory (e.g. symlink to real ~/Library/Keychains).
        let sym_kc_dir_home = root.join("sym-kc-dir-home");
        fs::create_dir_all(sym_kc_dir_home.join("Library")).unwrap();
        symlink(&target, sym_kc_dir_home.join("Library/Keychains")).unwrap();
        assert!(ensure_isolated_keychain(&sym_kc_dir_home, None).is_err());

        // Refuses symlinked login.keychain-db file.
        let sym_kc_file_home = root.join("sym-kc-file-home");
        fs::create_dir_all(sym_kc_file_home.join("Library/Keychains")).unwrap();
        let external_file = target.join("fake.keychain-db");
        fs::write(&external_file, b"not-a-keychain").unwrap();
        symlink(
            &external_file,
            sym_kc_file_home.join("Library/Keychains/login.keychain-db"),
        )
        .unwrap();
        assert!(ensure_isolated_keychain(&sym_kc_file_home, None).is_err());

        // Refuses symlinked lock file.
        let sym_lock_home = root.join("sym-lock-home");
        fs::create_dir_all(sym_lock_home.join("Library/Keychains")).unwrap();
        let external_lock = target.join("ext.lock");
        fs::write(&external_lock, b"").unwrap();
        symlink(
            &external_lock,
            sym_lock_home.join("Library/Keychains/.trogdor-keychain.lock"),
        )
        .unwrap();
        assert!(ensure_isolated_keychain(&sym_lock_home, None).is_err());
    }

    #[test]
    fn isolated_keychain_handles_concurrent_bootstrap() {
        let dir = tempfile::tempdir().unwrap();
        let profile_home = dir.path().canonicalize().unwrap().join("concurrent-home");
        fs::create_dir_all(&profile_home).unwrap();

        let handles: Vec<_> = (0..4)
            .map(|_| {
                let p = profile_home.clone();
                std::thread::spawn(move || ensure_isolated_keychain(&p, None))
            })
            .collect();
        for h in handles {
            h.join().unwrap().unwrap();
        }
        let kc_path = profile_home.join("Library/Keychains/login.keychain-db");
        assert_eq!(inspect_macos_keychain(&kc_path), Some((true, true)));
    }
}

#[cfg(test)]
mod env_scrub_tests {
    use super::*;

    #[test]
    fn scrub_environment_removes_xdg_overrides_from_child_commands() {
        for key in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "xdg_config_home",
            "AGY_CONFIG_DIR",
            "GOOGLE_APPLICATION_CREDENTIALS",
        ] {
            assert!(is_scrubbed_env_var(key), "{key} must be scrubbed");
        }
        assert!(!is_scrubbed_env_var("PATH"));
        assert!(!is_scrubbed_env_var("HOME"));

        let mut cmd = Command::new("true");
        scrub_environment(&mut cmd);
        let removed: std::collections::HashSet<String> = cmd
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for key in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            if std::env::var_os(key).is_some() {
                assert!(removed.contains(key), "{key} should be scrubbed when set");
            }
        }
    }

    #[test]
    fn scrub_environment_unconditionally_strips_proxy_and_ca_overrides() {
        for key in [
            "HTTP_PROXY",
            "http_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "Http_Proxy",
            "ALL_PROXY",
            "all_proxy",
            "NO_PROXY",
            "no_proxy",
            "FTP_PROXY",
            "ftp_proxy",
            "GRPC_PROXY_EXP",
            "grpc_proxy_exp",
            "SSL_CERT_FILE",
            "ssl_cert_file",
            "SSL_CERT_DIR",
            "CURL_CA_BUNDLE",
            "REQUESTS_CA_BUNDLE",
            "AWS_CA_BUNDLE",
            "GIT_SSL_CAINFO",
            "GRPC_DEFAULT_SSL_ROOTS_FILE_PATH",
            "NODE_EXTRA_CA_CERTS",
            "PIP_CERT",
            "NPM_CONFIG_CAFILE",
            "npm_config_cafile",
        ] {
            assert!(is_scrubbed_env_var(key), "{key} must be scrubbed");
        }
        for safe in ["PATH", "HOME", "TERM", "USER", "SHELL", "LANG"] {
            assert!(!is_scrubbed_env_var(safe), "{safe} must not be scrubbed");
        }

        let mut cmd = Command::new("true");
        // Even if a caller had proxy/CA vars set earlier, scrub_environment removes them all.
        cmd.env("HTTP_PROXY", "http://127.0.0.1:49630")
            .env("https_proxy", "http://127.0.0.1:49630")
            .env("SSL_CERT_FILE", "/tmp/proxy_cert_dead.pem")
            .env("NODE_EXTRA_CA_CERTS", "/tmp/proxy_cert_dead.pem")
            .env("npm_config_cafile", "/tmp/proxy_cert_dead.pem");
        scrub_environment(&mut cmd);

        let removed: std::collections::HashSet<String> = cmd
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for key in SHELL_UNSET_PROXY_AND_CA_VARS {
            assert!(
                removed.contains(*key),
                "{key} must be explicitly removed on Command"
            );
        }
        assert!(
            !cmd.get_envs()
                .any(|(k, v)| v.is_some() && is_scrubbed_env_var(&k.to_string_lossy())),
            "no scrubbed proxy/CA var may remain set on Command"
        );
    }
}
