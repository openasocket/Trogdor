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
#[cfg(any(target_os = "linux", all(test, unix)))]
pub(crate) fn is_trusted_ostree_home_link_with(
    candidate: &Path,
    expected_link: &Path,
    expected_abs_target: &Path,
    expected_uid: u32,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    if candidate != expected_link {
        return false;
    }
    let Ok(meta) = fs::symlink_metadata(candidate) else {
        return false;
    };
    if !is_link(&meta) || meta.uid() != expected_uid {
        return false;
    }
    let Ok(target) = fs::read_link(candidate) else {
        return false;
    };
    if target != expected_abs_target && target != Path::new("var/home") {
        return false;
    }
    let resolved = if target.is_absolute() {
        target
    } else {
        candidate.parent().unwrap_or(Path::new("/")).join(target)
    };
    fs::symlink_metadata(&resolved).is_ok_and(|m| m.is_dir() && !is_link(&m))
}

/// Reject symlinks in `path` or any non-system-alias ancestor component.
/// On macOS, `/var`, `/tmp`, and `/etc` are OS-managed symlinks into `/private/*`; allow those exact top-level aliases.
/// On ostree Linux distros (Fedora Silverblue / Kinoite / Bazzite), allow root-owned `/home -> /var/home`.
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
        #[cfg(target_os = "linux")]
        if is_trusted_ostree_home_link_with(&acc, Path::new("/home"), Path::new("/var/home"), 0) {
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

#[cfg(target_os = "macos")]
const ISOLATED_KEYCHAIN_SERVICE: &str = "dev.trogdor.isolated-keychain.v1";
#[cfg(target_os = "macos")]
static MACOS_KEYCHAIN_BOOTSTRAP_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(target_os = "macos")]
fn acquire_user_securityd_bootstrap_lock()
-> Result<(std::sync::MutexGuard<'static, ()>, Option<fs::File>)> {
    use fs2::FileExt;
    use std::os::unix::fs::OpenOptionsExt;

    let mem_guard = MACOS_KEYCHAIN_BOOTSTRAP_MUTEX
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let file_guard = if let Some(os_home) = crate::shim::os_home_dir()
        && reject_symlink_ancestors(&os_home, "OS home directory").is_ok()
        && let Ok(os_home_canon) = os_home.canonicalize()
    {
        let user_kc_dir = os_home_canon.join("Library/Keychains");
        if fs::symlink_metadata(&user_kc_dir).is_ok_and(|m| !is_link(&m) && m.is_dir()) {
            let lock_path = user_kc_dir.join(".trogdor-isolated-bootstrap.lock");
            if reject_symlink_ancestors(&lock_path, "User keychain bootstrap lock").is_ok() {
                if let Ok(f) = fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(&lock_path)
                    && f.metadata().is_ok_and(|m| !is_link(&m) && m.is_file())
                    && f.lock_exclusive().is_ok()
                {
                    Some(f)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    Ok((mem_guard, file_guard))
}

#[cfg(target_os = "macos")]
const ISOLATED_KEYCHAIN_LOCK_TIMEOUT_SECS: u32 = 3600;

/// On macOS, ensure an isolated, CSPRNG-protected keychain exists and is unlocked at
/// `<profile_home>/Library/Keychains/login.keychain-db` with lock-on-sleep and a 1-hour
/// idle lock timeout (`-l -u -t 3600`), storing the per-profile 32-byte passphrase in the
/// user's real macOS login Keychain without ever exposing secrets in command-line arguments.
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
    // Keychains directory, unlocked, and configured with lock-on-sleep + <=1h timeout,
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

    // Serialize concurrent launches across both threads and processes so per-UID macOS
    // `securityd` domain keychain list updates never evict an in-flight profile unlock.
    let (_securityd_mem_guard, _securityd_file_guard) = acquire_user_securityd_bootstrap_lock()?;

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

    let stored_pass = load_isolated_keychain_passphrase(&home_canon)?;
    let kc_arg = keychain_path.as_os_str();
    let mut needs_migration_if_unlock_fails = false;
    let active_pass = if fs::symlink_metadata(&keychain_path).is_err() {
        let pass = match stored_pass {
            Some(existing) => existing,
            None => {
                let fresh = generate_isolated_keychain_passphrase()?;
                store_isolated_keychain_passphrase(&home_canon, &fresh)?;
                fresh
            }
        };
        if let Err(err) = sec_keychain_create(&keychain_path, &pass)
            && fs::symlink_metadata(&keychain_path).is_err()
        {
            return Err(err);
        }
        pass
    } else {
        let kc_meta = fs::symlink_metadata(&keychain_path)?;
        ensure!(
            !is_link(&kc_meta) && kc_meta.is_file(),
            "Isolated macOS keychain must be a regular file, not a symbolic link."
        );
        fs::set_permissions(&keychain_path, fs::Permissions::from_mode(0o600))?;

        match stored_pass {
            None => {
                // Migrate legacy empty-passphrase isolated keychain in place without losing items.
                // If migration fails specifically with errSecAuthFailed (-25293), the existing
                // isolated keychain was encrypted with a CSPRNG passphrase that is no longer
                // present in the user's login Keychain (cryptographically unrecoverable).
                // Persist a fresh secret first (fail closed if login Keychain is unavailable),
                // then quarantine the orphaned file and initialize a fresh isolated keychain.
                let fresh = generate_isolated_keychain_passphrase()?;
                let _ = sec_keychain_lock(&keychain_path);
                match migrate_legacy_empty_keychain(&keychains_dir, &keychain_path, &fresh)? {
                    LegacyMigrationOutcome::Migrated => {
                        store_isolated_keychain_passphrase(&home_canon, &fresh)?;
                    }
                    LegacyMigrationOutcome::WrongPassphrase => {
                        store_isolated_keychain_passphrase(&home_canon, &fresh)?;
                        if let Err(err) = recreate_orphaned_isolated_keychain(
                            &keychains_dir,
                            &keychain_path,
                            &fresh,
                        ) {
                            delete_isolated_keychain_passphrase(&home_canon);
                            return Err(err);
                        }
                    }
                }
                fresh
            }
            Some(pass) => {
                needs_migration_if_unlock_fails = true;
                pass
            }
        }
    };

    let kc_meta = fs::symlink_metadata(&keychain_path)
        .context("Isolated macOS keychain file was not created.")?;
    ensure!(
        !is_link(&kc_meta) && kc_meta.is_file(),
        "Isolated macOS keychain must be a regular file, not a symbolic link."
    );
    fs::set_permissions(&keychain_path, fs::Permissions::from_mode(0o600))?;

    // Register in the isolated HOME's user domain search list & default keychain BEFORE unlocking
    // so securityd binds and retains the current keychain file inode across CFRelease.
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

    if needs_migration_if_unlock_fails && isolated_keychain_unlocked(&keychain_path) {
        let _ = sec_keychain_lock(&keychain_path);
    }
    if !isolated_keychain_unlocked(&keychain_path) {
        let unlock_rc = sec_keychain_unlock(&keychain_path, &active_pass)?;
        if !isolated_keychain_unlocked(&keychain_path) && needs_migration_if_unlock_fails {
            match migrate_legacy_empty_keychain(&keychains_dir, &keychain_path, &active_pass)? {
                LegacyMigrationOutcome::Migrated => {}
                LegacyMigrationOutcome::WrongPassphrase if unlock_rc == -25293 => {
                    // Neither the stored passphrase nor an empty legacy passphrase unlocks
                    // this isolated keychain (both returned errSecAuthFailed -25293).
                    // Quarantine the unrecoverable file and recreate with the stored passphrase.
                    recreate_orphaned_isolated_keychain(
                        &keychains_dir,
                        &keychain_path,
                        &active_pass,
                    )?;
                }
                LegacyMigrationOutcome::WrongPassphrase => {
                    bail!("Could not unlock isolated macOS keychain (OSStatus {unlock_rc}).");
                }
            }
            let _ = run_isolated_security(
                &home_canon,
                &[
                    OsStr::new("list-keychains"),
                    OsStr::new("-d"),
                    OsStr::new("user"),
                    OsStr::new("-s"),
                    kc_arg,
                ],
            )?;
            let _ = run_isolated_security(
                &home_canon,
                &[
                    OsStr::new("default-keychain"),
                    OsStr::new("-d"),
                    OsStr::new("user"),
                    OsStr::new("-s"),
                    kc_arg,
                ],
            )?;
            let _ = sec_keychain_unlock(&keychain_path, &active_pass)?;
        }
    }
    ensure!(
        isolated_keychain_unlocked(&keychain_path),
        "Could not unlock isolated macOS keychain with stored profile passphrase."
    );

    // Enforce lock-on-sleep (`-l`) and a 1-hour idle auto-lock timeout (`-u -t 3600`).
    let settings_out = run_isolated_security(
        &home_canon,
        &[
            OsStr::new("set-keychain-settings"),
            OsStr::new("-l"),
            OsStr::new("-u"),
            OsStr::new("-t"),
            OsStr::new("3600"),
            kc_arg,
        ],
    )?;
    ensure!(
        settings_out.status.success(),
        "Could not configure isolated macOS keychain settings ({}): {}",
        settings_out.status,
        String::from_utf8_lossy(&settings_out.stderr).trim()
    );

    fs::set_permissions(&keychain_path, fs::Permissions::from_mode(0o600))?;
    ensure!(
        is_isolated_keychain_ready(&keychains_dir, &keychain_path),
        "Isolated macOS keychain is not unlocked with hardened sleep/idle lock settings after bootstrap."
    );
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn ensure_isolated_keychain(_profile_home: &Path, _native_home: Option<&Path>) -> Result<()> {
    Ok(())
}

#[cfg(target_os = "macos")]
fn isolated_keychain_account_id(home_canon: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let digest = ring::digest::digest(&ring::digest::SHA256, home_canon.as_os_str().as_bytes());
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(target_os = "macos")]
fn generate_isolated_keychain_passphrase() -> Result<zeroize::Zeroizing<String>> {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use ring::rand::{SecureRandom, SystemRandom};
    use zeroize::Zeroizing;

    let rng = SystemRandom::new();
    let mut raw = Zeroizing::new([0u8; 32]);
    rng.fill(&mut *raw).map_err(|_| {
        anyhow::anyhow!("OS CSPRNG failed while generating isolated keychain passphrase.")
    })?;
    Ok(Zeroizing::new(URL_SAFE_NO_PAD.encode(*raw)))
}

#[cfg(all(target_os = "macos", not(test)))]
fn open_real_login_keychain() -> Result<security_framework::os::macos::keychain::SecKeychain> {
    use security_framework::os::macos::keychain::SecKeychain;

    if let Some(os_home) = crate::shim::os_home_dir() {
        reject_symlink_ancestors(&os_home, "OS home directory")?;
        if let Ok(os_home_canon) = os_home.canonicalize() {
            let login_db = os_home_canon.join("Library/Keychains/login.keychain-db");
            if let Ok(meta) = fs::symlink_metadata(&login_db) {
                reject_symlink_ancestors(&login_db, "User login keychain")?;
                ensure!(
                    !is_link(&meta) && meta.is_file(),
                    "User login keychain must be a regular file, not a symbolic link."
                );
                return SecKeychain::open(&login_db).map_err(|e| {
                    anyhow::anyhow!("Could not open user login Keychain ({}).", e.code())
                });
            }
        }
    }
    SecKeychain::default()
        .map_err(|e| anyhow::anyhow!("Could not open default user Keychain ({}).", e.code()))
}

#[cfg(target_os = "macos")]
fn with_os_keychain<T>(
    access: crate::credentials::KeychainAccess,
    op: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let mut inner_err: Option<anyhow::Error> = None;
    let res = crate::credentials::with_keychain_interaction(access, || match op() {
        Ok(v) => Ok(v),
        Err(e) => {
            inner_err = Some(e);
            Err(crate::credentials::KeychainError::Invalid(
                "Isolated keychain operation failed.".into(),
            ))
        }
    });
    match res {
        Ok(v) => Ok(v),
        Err(kc_err) => match inner_err {
            Some(e) => Err(e),
            None => bail!("{kc_err}"),
        },
    }
}

#[cfg(target_os = "macos")]
fn with_silent_os_keychain<T>(op: impl FnOnce() -> Result<T>) -> Result<T> {
    with_os_keychain(crate::credentials::KeychainAccess::Silent, op)
}

#[cfg(target_os = "macos")]
fn is_keychain_acl_denial(code: i32) -> bool {
    // -25293 = errSecAuthFailed (binary CDHash/ACL mismatch under silent mode)
    // -25308 = errSecInteractionNotAllowed (locked keychain or ACL prompt blocked by silent mode)
    matches!(code, -25293 | -25308)
}

#[cfg(target_os = "macos")]
fn should_retry_keychain_interactively(code: i32, stdin_is_tty: bool) -> bool {
    stdin_is_tty && is_keychain_acl_denial(code)
}

#[cfg(target_os = "macos")]
fn format_isolated_keychain_read_error(code: i32) -> String {
    if is_keychain_acl_denial(code) {
        format!(
            "macOS Keychain blocked reading the isolated profile secret (OSStatus {code}) — \
             usually because Trogdor.app was rebuilt with a new ad-hoc signature or another Trogdor binary created the entry. \
             Launch from Terminal and click 'Always Allow' when prompted, or delete the stale '{ISOLATED_KEYCHAIN_SERVICE}' item in Keychain Access and retry."
        )
    } else {
        format!("Could not read isolated profile secret from user login Keychain ({code}).")
    }
}

#[cfg(all(target_os = "macos", test))]
static TEST_ISOLATED_KEYCHAIN_PASSPHRASES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, zeroize::Zeroizing<String>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(all(target_os = "macos", not(test)))]
fn load_isolated_keychain_passphrase(
    home_canon: &Path,
) -> Result<Option<zeroize::Zeroizing<String>>> {
    use zeroize::Zeroizing;

    let account = isolated_keychain_account_id(home_canon);
    let read_once = |access: crate::credentials::KeychainAccess| -> Result<Result<Option<Zeroizing<String>>, i32>> {
        with_os_keychain(access, || {
            let kc = open_real_login_keychain()?;
            match kc.find_generic_password(ISOLATED_KEYCHAIN_SERVICE, &account) {
                Ok((bytes, _item)) => {
                    ensure!(
                        (32..=256).contains(&bytes.len()),
                        "Stored isolated keychain passphrase has invalid length."
                    );
                    let s = std::str::from_utf8(bytes.as_ref())
                        .context("Stored isolated keychain passphrase is invalid UTF-8.")?;
                    Ok(Ok(Some(Zeroizing::new(s.to_string()))))
                }
                Err(e) if e.code() == -25300 => Ok(Ok(None)),
                Err(e) => Ok(Err(e.code())),
            }
        })
    };

    match read_once(crate::credentials::KeychainAccess::Silent)? {
        Ok(found) => Ok(found),
        Err(code) => {
            let stdin_is_tty = unsafe { libc::isatty(libc::STDIN_FILENO) == 1 };
            if should_retry_keychain_interactively(code, stdin_is_tty) {
                match read_once(crate::credentials::KeychainAccess::UserInitiated)? {
                    Ok(found) => return Ok(found),
                    Err(retry_code) => bail!("{}", format_isolated_keychain_read_error(retry_code)),
                }
            }
            bail!("{}", format_isolated_keychain_read_error(code))
        }
    }
}

#[cfg(all(target_os = "macos", test))]
fn load_isolated_keychain_passphrase(
    home_canon: &Path,
) -> Result<Option<zeroize::Zeroizing<String>>> {
    let account = isolated_keychain_account_id(home_canon);
    let guard = TEST_ISOLATED_KEYCHAIN_PASSPHRASES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    Ok(guard.get(&account).cloned())
}

/// Collect canonical paths for the current executable and its sibling (`trogdor` <-> `trogdor-desktop`)
/// inside the same directory so newly created Keychain items trust both binaries in `Trogdor.app`.
#[cfg(all(target_os = "macos", not(test)))]
fn trusted_sibling_app_paths() -> Vec<PathBuf> {
    let Ok(exe) = std::env::current_exe().and_then(|p| p.canonicalize()) else {
        return Vec::new();
    };
    let mut paths = vec![exe.clone()];
    if let (Some(dir), Some(name)) = (exe.parent(), exe.file_name().and_then(|n| n.to_str())) {
        let sibling_name = match name {
            "trogdor" => Some("trogdor-desktop"),
            "trogdor-desktop" => Some("trogdor"),
            _ => None,
        };
        if let Some(sib) = sibling_name {
            let sib_path = dir.join(sib);
            if fs::symlink_metadata(&sib_path).is_ok_and(|m| !is_link(&m) && m.is_file())
                && let Ok(canon) = sib_path.canonicalize()
            {
                paths.push(canon);
            }
        }
    }
    paths
}

#[cfg(all(target_os = "macos", not(test)))]
fn store_isolated_keychain_passphrase(home_canon: &Path, pass: &str) -> Result<()> {
    use std::ffi::{CString, c_void};
    use std::os::unix::ffi::OsStrExt;

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainOpen(path_name: *const libc::c_char, keychain: *mut *mut c_void) -> i32;
        fn SecTrustedApplicationCreateFromPath(
            path: *const libc::c_char,
            app: *mut *mut c_void,
        ) -> i32;
        fn SecAccessCreate(
            descriptor: *const c_void,
            trusted_list: *const c_void,
            access_ref: *mut *mut c_void,
        ) -> i32;
        fn SecKeychainItemCreateFromContent(
            item_class: u32,
            attr_list: *const c_void,
            length: u32,
            data: *const c_void,
            keychain_ref: *mut c_void,
            initial_access: *mut c_void,
            item_ref: *mut *mut c_void,
        ) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeArrayCallBacks: c_void;
        fn CFArrayCreate(
            allocator: *const c_void,
            values: *const *const c_void,
            num_values: isize,
            callbacks: *const c_void,
        ) -> *const c_void;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const libc::c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    #[repr(C)]
    struct SecKeychainAttribute {
        tag: u32,
        length: u32,
        data: *mut c_void,
    }
    #[repr(C)]
    struct SecKeychainAttributeList {
        count: u32,
        attr: *mut SecKeychainAttribute,
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_SEC_GENERIC_PASSWORD_ITEM_CLASS: u32 = u32::from_be_bytes(*b"genp");
    const K_SEC_SERVICE_ITEM_ATTR: u32 = u32::from_be_bytes(*b"svce");
    const K_SEC_ACCOUNT_ITEM_ATTR: u32 = u32::from_be_bytes(*b"acct");
    const K_SEC_LABEL_ITEM_ATTR: u32 = u32::from_be_bytes(*b"labl");

    let account = isolated_keychain_account_id(home_canon);
    // Remove any stale prior entry first (metadata-only delete, no ACL prompt) so we can create
    // a fresh item whose initial SecAccess trusts both `trogdor` and `trogdor-desktop`.
    delete_isolated_keychain_passphrase(home_canon);

    with_silent_os_keychain(|| {
        let mut created_with_shared_acl = false;
        let trusted_paths = trusted_sibling_app_paths();
        if !trusted_paths.is_empty()
            && let Some(os_home) = crate::shim::os_home_dir()
            && reject_symlink_ancestors(&os_home, "OS home directory").is_ok()
            && let Ok(os_home_canon) = os_home.canonicalize()
        {
            let login_db = os_home_canon.join("Library/Keychains/login.keychain-db");
            if let Ok(meta) = fs::symlink_metadata(&login_db)
                && reject_symlink_ancestors(&login_db, "User login keychain").is_ok()
                && !is_link(&meta)
                && meta.is_file()
                && let Ok(c_login) = CString::new(login_db.as_os_str().as_bytes())
                && let Ok(c_desc) = CString::new(ISOLATED_KEYCHAIN_SERVICE)
            {
                let mut kc_ref: *mut c_void = std::ptr::null_mut();
                if unsafe { SecKeychainOpen(c_login.as_ptr(), &mut kc_ref) } == 0
                    && !kc_ref.is_null()
                {
                    let mut apps: Vec<*const c_void> = Vec::new();
                    for p in &trusted_paths {
                        if let Ok(c_p) = CString::new(p.as_os_str().as_bytes()) {
                            let mut app_ref: *mut c_void = std::ptr::null_mut();
                            if unsafe {
                                SecTrustedApplicationCreateFromPath(c_p.as_ptr(), &mut app_ref)
                            } == 0
                                && !app_ref.is_null()
                            {
                                apps.push(app_ref.cast_const());
                            }
                        }
                    }
                    if !apps.is_empty() {
                        let cf_desc = unsafe {
                            CFStringCreateWithCString(
                                std::ptr::null(),
                                c_desc.as_ptr(),
                                K_CF_STRING_ENCODING_UTF8,
                            )
                        };
                        let cf_arr = unsafe {
                            CFArrayCreate(
                                std::ptr::null(),
                                apps.as_ptr(),
                                apps.len() as isize,
                                &raw const kCFTypeArrayCallBacks,
                            )
                        };
                        let mut access_ref: *mut c_void = std::ptr::null_mut();
                        if !cf_desc.is_null()
                            && !cf_arr.is_null()
                            && unsafe { SecAccessCreate(cf_desc, cf_arr, &mut access_ref) } == 0
                            && !access_ref.is_null()
                        {
                            let mut svc_bytes = ISOLATED_KEYCHAIN_SERVICE.as_bytes().to_vec();
                            let mut acct_bytes = account.as_bytes().to_vec();
                            let mut label_bytes = ISOLATED_KEYCHAIN_SERVICE.as_bytes().to_vec();
                            let mut attrs = [
                                SecKeychainAttribute {
                                    tag: K_SEC_SERVICE_ITEM_ATTR,
                                    length: svc_bytes.len() as u32,
                                    data: svc_bytes.as_mut_ptr().cast::<c_void>(),
                                },
                                SecKeychainAttribute {
                                    tag: K_SEC_ACCOUNT_ITEM_ATTR,
                                    length: acct_bytes.len() as u32,
                                    data: acct_bytes.as_mut_ptr().cast::<c_void>(),
                                },
                                SecKeychainAttribute {
                                    tag: K_SEC_LABEL_ITEM_ATTR,
                                    length: label_bytes.len() as u32,
                                    data: label_bytes.as_mut_ptr().cast::<c_void>(),
                                },
                            ];
                            let attr_list = SecKeychainAttributeList {
                                count: attrs.len() as u32,
                                attr: attrs.as_mut_ptr(),
                            };
                            let mut item_ref: *mut c_void = std::ptr::null_mut();
                            let rc = unsafe {
                                SecKeychainItemCreateFromContent(
                                    K_SEC_GENERIC_PASSWORD_ITEM_CLASS,
                                    (&raw const attr_list).cast::<c_void>(),
                                    pass.len() as u32,
                                    pass.as_ptr().cast::<c_void>(),
                                    kc_ref,
                                    access_ref,
                                    &mut item_ref,
                                )
                            };
                            if !item_ref.is_null() {
                                unsafe { CFRelease(item_ref) };
                            }
                            if rc == 0 {
                                created_with_shared_acl = true;
                            }
                            unsafe { CFRelease(access_ref) };
                        }
                        if !cf_arr.is_null() {
                            unsafe { CFRelease(cf_arr) };
                        }
                        if !cf_desc.is_null() {
                            unsafe { CFRelease(cf_desc) };
                        }
                    }
                    for a in apps {
                        unsafe { CFRelease(a) };
                    }
                    unsafe { CFRelease(kc_ref) };
                }
            }
        }
        if created_with_shared_acl {
            return Ok(());
        }
        let kc = open_real_login_keychain()?;
        kc.set_generic_password(ISOLATED_KEYCHAIN_SERVICE, &account, pass.as_bytes())
            .map_err(|e| {
                anyhow::anyhow!(
                    "Could not persist isolated profile secret in user login Keychain ({}).",
                    e.code()
                )
            })
    })
}

#[cfg(all(target_os = "macos", test))]
fn store_isolated_keychain_passphrase(home_canon: &Path, pass: &str) -> Result<()> {
    let account = isolated_keychain_account_id(home_canon);
    let mut guard = TEST_ISOLATED_KEYCHAIN_PASSPHRASES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.insert(account, zeroize::Zeroizing::new(pass.to_string()));
    Ok(())
}

#[cfg(all(target_os = "macos", not(test)))]
pub fn delete_isolated_keychain_passphrase(profile_home: &Path) {
    use std::ffi::{CString, c_void};
    use std::os::unix::ffi::OsStrExt;

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainOpen(path_name: *const libc::c_char, keychain: *mut *mut c_void) -> i32;
        fn SecKeychainFindGenericPassword(
            keychain_or_array: *const c_void,
            service_name_length: u32,
            service_name: *const libc::c_char,
            account_name_length: u32,
            account_name: *const libc::c_char,
            password_length: *mut u32,
            password_data: *mut *mut c_void,
            item_ref: *mut *mut c_void,
        ) -> i32;
        fn SecKeychainItemDelete(item_ref: *mut c_void) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    let home_canon = profile_home
        .canonicalize()
        .unwrap_or_else(|_| profile_home.to_path_buf());
    let account = isolated_keychain_account_id(&home_canon);
    let Ok(svc_len) = u32::try_from(ISOLATED_KEYCHAIN_SERVICE.len()) else {
        return;
    };
    let Ok(acct_len) = u32::try_from(account.len()) else {
        return;
    };
    let _ = with_silent_os_keychain(|| {
        let mut kc_ref: *mut c_void = std::ptr::null_mut();
        if let Some(os_home) = crate::shim::os_home_dir()
            && reject_symlink_ancestors(&os_home, "OS home directory").is_ok()
            && let Ok(os_home_canon) = os_home.canonicalize()
        {
            let login_db = os_home_canon.join("Library/Keychains/login.keychain-db");
            if let Ok(meta) = fs::symlink_metadata(&login_db)
                && reject_symlink_ancestors(&login_db, "User login keychain").is_ok()
                && !is_link(&meta)
                && meta.is_file()
                && let Ok(c_login) = CString::new(login_db.as_os_str().as_bytes())
            {
                let open_rc = unsafe { SecKeychainOpen(c_login.as_ptr(), &mut kc_ref) };
                if open_rc != 0 {
                    kc_ref = std::ptr::null_mut();
                }
            }
        }
        let mut item_ref: *mut c_void = std::ptr::null_mut();
        // Pass NULL for passwordLength/passwordData so deletion looks up the item by
        // service+account attributes without decrypting the secret or tripping per-binary ACLs
        // (e.g. trogdor-desktop deleting an item created by the trogdor CLI binary).
        let rc = unsafe {
            SecKeychainFindGenericPassword(
                kc_ref.cast_const(),
                svc_len,
                ISOLATED_KEYCHAIN_SERVICE.as_ptr().cast::<libc::c_char>(),
                acct_len,
                account.as_ptr().cast::<libc::c_char>(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut item_ref,
            )
        };
        if rc == 0 && !item_ref.is_null() {
            unsafe {
                let _ = SecKeychainItemDelete(item_ref);
                CFRelease(item_ref);
            }
        }
        if !kc_ref.is_null() {
            unsafe { CFRelease(kc_ref) };
        }
        Ok(())
    });
}

#[cfg(all(target_os = "macos", test))]
pub fn delete_isolated_keychain_passphrase(profile_home: &Path) {
    let home_canon = profile_home
        .canonicalize()
        .unwrap_or_else(|_| profile_home.to_path_buf());
    let account = isolated_keychain_account_id(&home_canon);
    let mut guard = TEST_ISOLATED_KEYCHAIN_PASSPHRASES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.remove(&account);
}

#[cfg(not(target_os = "macos"))]
pub fn delete_isolated_keychain_passphrase(_profile_home: &Path) {}

/// Best-effort cleanup of per-profile isolated macOS Keychain passphrases for every
/// `<profile_home>/Library/Keychains/login.keychain-db` found beneath `root`
/// (bounded traversal, never follows symlinks).
pub fn cleanup_isolated_keychain_passphrases_under(root: &Path) {
    #[cfg(target_os = "macos")]
    {
        fn walk(dir: &Path, depth: usize) {
            if depth > 6 {
                return;
            }
            let Ok(meta) = fs::symlink_metadata(dir) else {
                return;
            };
            if is_link(&meta) || !meta.is_dir() {
                return;
            }
            let kc_file = dir.join("Library/Keychains/login.keychain-db");
            if fs::symlink_metadata(&kc_file).is_ok_and(|m| !is_link(&m) && m.is_file()) {
                delete_isolated_keychain_passphrase(dir);
            }
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n == "Library" || n == ".git")
                {
                    continue;
                }
                if fs::symlink_metadata(&path).is_ok_and(|m| !is_link(&m) && m.is_dir()) {
                    walk(&path, depth + 1);
                }
            }
        }
        walk(root, 0);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = root;
    }
}

/// RAII drop guard that removes any isolated macOS Keychain passphrases created beneath `root`
/// before the directory is removed (e.g. when a `TempDir` drops in integration tests).
pub struct IsolatedKeychainGuard(PathBuf);

impl IsolatedKeychainGuard {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self(root.into())
    }
}

impl Drop for IsolatedKeychainGuard {
    fn drop(&mut self) {
        cleanup_isolated_keychain_passphrases_under(&self.0);
    }
}

#[cfg(target_os = "macos")]
fn sec_keychain_create(keychain_path: &Path, pass: &str) -> Result<()> {
    use std::ffi::{CString, c_void};
    use std::os::unix::ffi::OsStrExt;

    const K_SEC_PREFERENCES_DOMAIN_USER: u32 = 0;

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainCreate(
            path_name: *const libc::c_char,
            password_length: u32,
            password: *const c_void,
            prompt_user: u8,
            initial_access: *const c_void,
            keychain: *mut *mut c_void,
        ) -> i32;
        fn SecKeychainCopyDomainSearchList(domain: u32, search_list: *mut *const c_void) -> i32;
        fn SecKeychainSetDomainSearchList(domain: u32, search_list: *const c_void) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    /// `SecKeychainCreate` unconditionally appends the newly created keychain path to the
    /// calling process's user-domain search list (`~/Library/Preferences/com.apple.security.plist`).
    /// Snapshot and restore the caller's user-domain search list so creating an isolated
    /// profile keychain never leaks into the real user's Keychain search list.
    struct SearchListRestoreGuard(*const c_void);
    impl Drop for SearchListRestoreGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = SecKeychainSetDomainSearchList(K_SEC_PREFERENCES_DOMAIN_USER, self.0);
                    CFRelease(self.0);
                }
            }
        }
    }

    let c_path = CString::new(keychain_path.as_os_str().as_bytes())
        .context("Isolated keychain path contains NUL byte.")?;
    let pass_len = u32::try_from(pass.len()).context("Passphrase length overflow.")?;
    with_silent_os_keychain(|| {
        let mut prev_search_list: *const c_void = std::ptr::null();
        let copy_rc = unsafe {
            SecKeychainCopyDomainSearchList(K_SEC_PREFERENCES_DOMAIN_USER, &mut prev_search_list)
        };
        let _restore_guard = if copy_rc == 0 && !prev_search_list.is_null() {
            SearchListRestoreGuard(prev_search_list)
        } else {
            SearchListRestoreGuard(std::ptr::null())
        };

        let mut raw_ref: *mut c_void = std::ptr::null_mut();
        let rc = unsafe {
            SecKeychainCreate(
                c_path.as_ptr(),
                pass_len,
                pass.as_ptr().cast::<c_void>(),
                0,
                std::ptr::null(),
                &mut raw_ref,
            )
        };
        if !raw_ref.is_null() {
            unsafe { CFRelease(raw_ref) };
        }
        ensure!(
            rc == 0,
            "Could not create isolated macOS keychain (OSStatus {rc})."
        );
        Ok(())
    })
}

#[cfg(target_os = "macos")]
fn sec_keychain_unlock(keychain_path: &Path, pass: &str) -> Result<i32> {
    use std::ffi::{CString, c_void};
    use std::os::unix::ffi::OsStrExt;

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainOpen(path_name: *const libc::c_char, keychain: *mut *mut c_void) -> i32;
        fn SecKeychainUnlock(
            keychain: *mut c_void,
            password_length: u32,
            password: *const c_void,
            use_password: u8,
        ) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    let c_path = CString::new(keychain_path.as_os_str().as_bytes())
        .context("Isolated keychain path contains NUL byte.")?;
    let pass_len = u32::try_from(pass.len()).context("Passphrase length overflow.")?;
    with_silent_os_keychain(|| {
        let mut raw_ref: *mut c_void = std::ptr::null_mut();
        let open_rc = unsafe { SecKeychainOpen(c_path.as_ptr(), &mut raw_ref) };
        ensure!(
            open_rc == 0 && !raw_ref.is_null(),
            "Could not open isolated macOS keychain (OSStatus {open_rc})."
        );
        let rc = unsafe { SecKeychainUnlock(raw_ref, pass_len, pass.as_ptr().cast::<c_void>(), 1) };
        unsafe { CFRelease(raw_ref) };
        Ok(rc)
    })
}

#[cfg(target_os = "macos")]
fn sec_keychain_lock(keychain_path: &Path) -> Result<()> {
    use std::ffi::{CString, c_void};
    use std::os::unix::ffi::OsStrExt;

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainOpen(path_name: *const libc::c_char, keychain: *mut *mut c_void) -> i32;
        fn SecKeychainLock(keychain: *mut c_void) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    let c_path = CString::new(keychain_path.as_os_str().as_bytes())
        .context("Isolated keychain path contains NUL byte.")?;
    with_silent_os_keychain(|| {
        let mut raw_ref: *mut c_void = std::ptr::null_mut();
        let open_rc = unsafe { SecKeychainOpen(c_path.as_ptr(), &mut raw_ref) };
        ensure!(
            open_rc == 0 && !raw_ref.is_null(),
            "Could not open isolated macOS keychain (OSStatus {open_rc})."
        );
        let rc = unsafe { SecKeychainLock(raw_ref) };
        unsafe { CFRelease(raw_ref) };
        ensure!(
            rc == 0,
            "Could not lock isolated macOS keychain (OSStatus {rc})."
        );
        Ok(())
    })
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LegacyMigrationOutcome {
    Migrated,
    WrongPassphrase,
}

/// Migrate a legacy empty-passphrase isolated keychain to `new_pass` in place while preserving
/// stored items. Temporarily renames `login.keychain-db` inside the locked `0700` directory so
/// `securityd` does not intercept the `login.keychain-db` filename for Local Items.
///
/// Returns `Ok(LegacyMigrationOutcome::WrongPassphrase)` only when `SecKeychainChangePassword`
/// specifically returns `errSecAuthFailed` (`-25293`), proving the file is encrypted with a
/// non-empty passphrase rather than an empty legacy passphrase.
#[cfg(target_os = "macos")]
fn migrate_legacy_empty_keychain(
    keychains_dir: &Path,
    keychain_path: &Path,
    new_pass: &str,
) -> Result<LegacyMigrationOutcome> {
    use std::ffi::{CString, c_void};
    use std::os::unix::ffi::OsStrExt;

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainOpen(path_name: *const libc::c_char, keychain: *mut *mut c_void) -> i32;
        fn SecKeychainChangePassword(
            keychain: *mut c_void,
            old_password_length: u32,
            old_password: *const c_void,
            new_password_length: u32,
            new_password: *const c_void,
        ) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    let migrate_tmp = keychains_dir.join(format!(
        ".trogdor-migrate-{}.keychain-db",
        uuid::Uuid::new_v4()
    ));
    reject_symlink_ancestors(&migrate_tmp, "Isolated keychain migration staging")?;
    let raw_kc = read_bounded(keychain_path, 16 * 1024 * 1024)
        .context("Could not read legacy isolated keychain for passphrase migration.")?;
    write_private_new(&migrate_tmp, &raw_kc)
        .context("Could not stage legacy isolated keychain copy for passphrase migration.")?;

    let change_res = (|| -> Result<LegacyMigrationOutcome> {
        let new_len = u32::try_from(new_pass.len()).context("Passphrase length overflow.")?;
        let c_tmp = CString::new(migrate_tmp.as_os_str().as_bytes())
            .context("Migration keychain path contains NUL byte.")?;
        with_silent_os_keychain(|| {
            let mut raw_ref: *mut c_void = std::ptr::null_mut();
            let open_rc = unsafe { SecKeychainOpen(c_tmp.as_ptr(), &mut raw_ref) };
            ensure!(
                open_rc == 0 && !raw_ref.is_null(),
                "Could not open staged isolated keychain (OSStatus {open_rc})."
            );
            let empty = b"";
            let rc = unsafe {
                SecKeychainChangePassword(
                    raw_ref,
                    0,
                    empty.as_ptr().cast::<c_void>(),
                    new_len,
                    new_pass.as_ptr().cast::<c_void>(),
                )
            };
            unsafe { CFRelease(raw_ref) };
            if rc == -25293 {
                return Ok(LegacyMigrationOutcome::WrongPassphrase);
            }
            ensure!(
                rc == 0,
                "Could not migrate isolated macOS keychain passphrase (OSStatus {rc})."
            );
            Ok(LegacyMigrationOutcome::Migrated)
        })
    })();

    match change_res {
        Err(err) => {
            let _ = fs::remove_file(&migrate_tmp);
            Err(err)
        }
        Ok(LegacyMigrationOutcome::WrongPassphrase) => {
            let _ = fs::remove_file(&migrate_tmp);
            Ok(LegacyMigrationOutcome::WrongPassphrase)
        }
        Ok(LegacyMigrationOutcome::Migrated) => {
            if let Err(err) = fs::rename(&migrate_tmp, keychain_path) {
                let _ = fs::remove_file(&migrate_tmp);
                return Err(err).context("Could not commit migrated isolated keychain.");
            }
            Ok(LegacyMigrationOutcome::Migrated)
        }
    }
}

/// Quarantine an unrecoverable isolated keychain whose random passphrase was lost or
/// mismatched, keeping at most one bounded `0600` backup (`login.keychain-db.orphaned`),
/// and initialize a fresh isolated keychain encrypted with `fresh_pass`.
#[cfg(target_os = "macos")]
fn recreate_orphaned_isolated_keychain(
    keychains_dir: &Path,
    keychain_path: &Path,
    fresh_pass: &str,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    reject_symlink_ancestors(keychain_path, "Isolated keychain")?;
    let kc_meta = fs::symlink_metadata(keychain_path)?;
    ensure!(
        !is_link(&kc_meta) && kc_meta.is_file(),
        "Isolated macOS keychain must be a regular file, not a symbolic link."
    );

    let backup_path = keychains_dir.join("login.keychain-db.orphaned");
    reject_symlink_ancestors(&backup_path, "Isolated keychain backup")?;
    if let Ok(backup_meta) = fs::symlink_metadata(&backup_path) {
        ensure!(
            !is_link(&backup_meta) && backup_meta.is_file(),
            "Isolated macOS keychain backup path must not be a symbolic link or directory."
        );
        fs::remove_file(&backup_path)
            .context("Could not replace prior orphaned isolated keychain backup.")?;
    }

    fs::rename(keychain_path, &backup_path)
        .context("Could not quarantine unrecoverable isolated macOS keychain.")?;
    let _ = fs::set_permissions(&backup_path, fs::Permissions::from_mode(0o600));

    sec_keychain_create(keychain_path, fresh_pass)?;
    eprintln!(
        "Trogdor: Isolated profile keychain secret was missing or mismatched; initialized a fresh isolated keychain (previous file archived as login.keychain-db.orphaned). Sign in if prompted."
    );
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MacosKeychainInspection {
    unlocked: bool,
    lock_on_sleep: u8,
    lock_interval: u32,
}

#[cfg(target_os = "macos")]
fn isolated_keychain_unlocked(keychain_path: &Path) -> bool {
    inspect_macos_keychain(keychain_path).is_some_and(|st| st.unlocked)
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
    inspect_macos_keychain(keychain_path).is_some_and(|st| {
        st.unlocked
            && st.lock_on_sleep != 0
            && st.lock_interval > 0
            && st.lock_interval <= ISOLATED_KEYCHAIN_LOCK_TIMEOUT_SECS
    })
}

#[cfg(target_os = "macos")]
fn inspect_macos_keychain(keychain_path: &Path) -> Option<MacosKeychainInspection> {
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
        return Some(MacosKeychainInspection {
            unlocked: false,
            lock_on_sleep: 0,
            lock_interval: 0,
        });
    }

    let mut settings = SecKeychainSettings {
        version: SEC_KEYCHAIN_SETTINGS_VERS1,
        lock_on_sleep: 0,
        use_lock_interval: 0,
        lock_interval: 0,
    };
    if unsafe { SecKeychainCopySettings(kc.0, &mut settings) } != 0 {
        return None;
    }
    Some(MacosKeychainInspection {
        unlocked: true,
        lock_on_sleep: settings.lock_on_sleep,
        lock_interval: settings.lock_interval,
    })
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

        // Keychain is unlocked, CSPRNG-passphrase protected, and configured with lock-on-sleep + 1h timeout.
        let st = inspect_macos_keychain(&kc_path).expect("keychain must inspect cleanly");
        assert!(st.unlocked);
        assert_ne!(st.lock_on_sleep, 0, "lock_on_sleep must be enabled");
        assert_eq!(
            st.lock_interval, ISOLATED_KEYCHAIN_LOCK_TIMEOUT_SECS,
            "lock_interval must be bounded to 3600s"
        );
        let stored_secret = load_isolated_keychain_passphrase(&profile_home)
            .unwrap()
            .expect("per-profile CSPRNG passphrase must be stored in real login Keychain");
        assert!(
            stored_secret.len() >= 43,
            "32-byte base64url CSPRNG secret must be >=43 chars"
        );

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

        // Simulating a locked keychain (e.g. after sleep or timeout):
        // 1) empty passphrase MUST NOT unlock it;
        // 2) re-bootstrapping unlocks it cleanly via the login-Keychain CSPRNG secret.
        let lock = security_output(&profile_home, &["lock-keychain", kc_path.to_str().unwrap()]);
        assert!(lock.status.success(), "lock failed: {:?}", lock);
        assert!(!isolated_keychain_unlocked(&kc_path));

        let _ = sec_keychain_unlock(&kc_path, "");
        assert!(
            !isolated_keychain_unlocked(&kc_path),
            "empty passphrase must never unlock CSPRNG-protected isolated keychain"
        );

        ensure_isolated_keychain(&profile_home, Some(&fake_native)).unwrap();
        let st_after = inspect_macos_keychain(&kc_path).unwrap();
        assert!(st_after.unlocked);
        assert_ne!(st_after.lock_on_sleep, 0);
        assert_eq!(st_after.lock_interval, ISOLATED_KEYCHAIN_LOCK_TIMEOUT_SECS);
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
        delete_isolated_keychain_passphrase(&profile_home);
    }

    #[test]
    fn isolated_keychain_migrates_legacy_empty_passphrase_keychain_preserving_items() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let profile_home = root.join("legacy-empty-kc-home");
        let keychains_dir = profile_home.join("Library/Keychains");
        private_dir(&keychains_dir).unwrap();
        let kc_path = keychains_dir.join("login.keychain-db");

        // Guard synthetic legacy setup with the same securityd lock so parallel tests
        // calling `list-keychains -d user -s` cannot race `add-generic-password` setup.
        {
            let (_g1, _g2) = acquire_user_securityd_bootstrap_lock().unwrap();
            sec_keychain_create(&kc_path, "").unwrap();
            let _ = security_output(
                &profile_home,
                &[
                    "list-keychains",
                    "-d",
                    "user",
                    "-s",
                    kc_path.to_str().unwrap(),
                ],
            );
            let _ = security_output(
                &profile_home,
                &[
                    "default-keychain",
                    "-d",
                    "user",
                    "-s",
                    kc_path.to_str().unwrap(),
                ],
            );
            let _ = security_output(
                &profile_home,
                &["set-keychain-settings", kc_path.to_str().unwrap()],
            );
            let add = security_output(
                &profile_home,
                &[
                    "add-generic-password",
                    "-s",
                    "trogdor.legacy.item",
                    "-a",
                    "token",
                    "-w",
                    "legacy-secret-preserved",
                ],
            );
            assert!(add.status.success(), "legacy add failed: {:?}", add);
        }

        // Upgrade via ensure_isolated_keychain: must re-key to CSPRNG secret, apply -l -u -t 3600,
        // reject empty passphrase after locking, and preserve the stored credential item.
        ensure_isolated_keychain(&profile_home, None).unwrap();
        let st = inspect_macos_keychain(&kc_path).unwrap();
        assert!(st.unlocked);
        assert_ne!(st.lock_on_sleep, 0);
        assert_eq!(st.lock_interval, ISOLATED_KEYCHAIN_LOCK_TIMEOUT_SECS);

        sec_keychain_lock(&kc_path).unwrap();
        assert!(!isolated_keychain_unlocked(&kc_path));
        let _ = sec_keychain_unlock(&kc_path, "");
        assert!(
            !isolated_keychain_unlocked(&kc_path),
            "migrated legacy keychain must reject empty passphrase"
        );

        ensure_isolated_keychain(&profile_home, None).unwrap();
        let find = security_output(
            &profile_home,
            &[
                "find-generic-password",
                "-s",
                "trogdor.legacy.item",
                "-a",
                "token",
                "-w",
            ],
        );
        assert!(
            find.status.success(),
            "find migrated item failed: {:?}",
            find
        );
        assert_eq!(
            String::from_utf8_lossy(&find.stdout).trim(),
            "legacy-secret-preserved"
        );
        delete_isolated_keychain_passphrase(&profile_home);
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
        let st = inspect_macos_keychain(&kc_path).unwrap();
        assert!(st.unlocked);
        assert_ne!(st.lock_on_sleep, 0);
        assert_eq!(st.lock_interval, ISOLATED_KEYCHAIN_LOCK_TIMEOUT_SECS);
        delete_isolated_keychain_passphrase(&profile_home);
    }

    #[test]
    fn isolated_keychain_does_not_pollute_caller_search_list() {
        let dir = tempfile::tempdir().unwrap();
        let profile_home = dir.path().canonicalize().unwrap().join("no-pollute-home");
        fs::create_dir_all(&profile_home).unwrap();
        let kc_path = profile_home.join("Library/Keychains/login.keychain-db");
        let kc_needle = kc_path.to_string_lossy().into_owned();

        let caller_home = std::env::var_os("HOME").map(PathBuf::from);
        let os_home = crate::shim::os_home_dir();

        ensure_isolated_keychain(&profile_home, None).unwrap();

        for check_home in [caller_home, os_home].into_iter().flatten() {
            let out = security_output(&check_home, &["list-keychains", "-d", "user"]);
            assert!(out.status.success(), "{:?}", out);
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                !stdout.contains(&kc_needle),
                "isolated keychain {kc_needle} leaked into {} search list: {stdout}",
                check_home.display()
            );
        }

        // Isolated profile's own search list MUST still contain its isolated keychain.
        let iso_out = security_output(&profile_home, &["list-keychains", "-d", "user"]);
        assert!(iso_out.status.success(), "{:?}", iso_out);
        assert!(
            String::from_utf8_lossy(&iso_out.stdout).contains(&kc_needle),
            "isolated profile search list must contain {kc_needle}"
        );

        delete_isolated_keychain_passphrase(&profile_home);
    }

    #[test]
    fn keychain_acl_denial_retries_only_on_interactive_tty_and_explains_recovery() {
        assert!(should_retry_keychain_interactively(-25293, true));
        assert!(should_retry_keychain_interactively(-25308, true));
        assert!(!should_retry_keychain_interactively(-25293, false));
        assert!(!should_retry_keychain_interactively(-25308, false));
        assert!(!should_retry_keychain_interactively(-25300, true));

        let msg = format_isolated_keychain_read_error(-25293);
        assert!(msg.contains("-25293"));
        assert!(msg.contains("Always Allow"));
        assert!(msg.contains(ISOLATED_KEYCHAIN_SERVICE));
    }

    #[test]
    fn orphaned_isolated_keychain_recovers_on_missing_or_mismatched_passphrase_and_rejects_backup_symlink()
     {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let profile_home = root.join("orphaned-home");
        fs::create_dir_all(&profile_home).unwrap();

        // 1. Bootstrap a normal CSPRNG-encrypted isolated keychain.
        ensure_isolated_keychain(&profile_home, None).unwrap();
        let keychains_dir = profile_home.join("Library/Keychains");
        let kc_path = keychains_dir.join("login.keychain-db");
        let backup_path = keychains_dir.join("login.keychain-db.orphaned");
        assert!(!backup_path.exists());

        // 2. Simulate missing passphrase in user login Keychain (e.g., deleted/cleaned Keychain item).
        sec_keychain_lock(&kc_path).unwrap();
        delete_isolated_keychain_passphrase(&profile_home);

        // 3. Symlink planted at backup path must fail closed and leave login Keychain clean.
        let decoy = root.join("decoy");
        fs::write(&decoy, b"keep").unwrap();
        symlink(&decoy, &backup_path).unwrap();
        assert!(ensure_isolated_keychain(&profile_home, None).is_err());
        assert_eq!(fs::read(&decoy).unwrap(), b"keep");
        assert!(
            load_isolated_keychain_passphrase(&profile_home)
                .unwrap()
                .is_none()
        );
        fs::remove_file(&backup_path).unwrap();

        // 4. Case 1 recovery (stored_pass == None): archives orphaned file (0600) and creates fresh keychain.
        ensure_isolated_keychain(&profile_home, None).unwrap();
        assert!(backup_path.is_file());
        assert_eq!(
            fs::symlink_metadata(&backup_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let st = inspect_macos_keychain(&kc_path).unwrap();
        assert!(st.unlocked);
        assert_ne!(st.lock_on_sleep, 0);
        assert_eq!(st.lock_interval, ISOLATED_KEYCHAIN_LOCK_TIMEOUT_SECS);

        // 5. Simulate mismatched stored passphrase (login Keychain has pass2, disk has pass1).
        sec_keychain_lock(&kc_path).unwrap();
        let wrong_pass = generate_isolated_keychain_passphrase().unwrap();
        store_isolated_keychain_passphrase(&profile_home, &wrong_pass).unwrap();
        ensure_isolated_keychain(&profile_home, None).unwrap();
        let st2 = inspect_macos_keychain(&kc_path).unwrap();
        assert!(st2.unlocked);
        assert_eq!(
            load_isolated_keychain_passphrase(&profile_home)
                .unwrap()
                .unwrap()
                .as_str(),
            wrong_pass.as_str()
        );

        delete_isolated_keychain_passphrase(&profile_home);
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

    #[cfg(unix)]
    #[test]
    fn ostree_home_symlink_exemption_requires_expected_owner_target_and_real_dir() {
        use std::os::unix::fs::{MetadataExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let var_home = root.join("var/home");
        fs::create_dir_all(&var_home).unwrap();
        let home_rel = root.join("home");
        symlink("var/home", &home_rel).unwrap();
        let uid = fs::symlink_metadata(&home_rel).unwrap().uid();

        // Relative "var/home" owned by expected uid with real target dir succeeds.
        assert!(is_trusted_ostree_home_link_with(
            &home_rel, &home_rel, &var_home, uid
        ));
        // Wrong owner uid (e.g. non-root user symlink when expecting uid 0) fails closed.
        assert!(!is_trusted_ostree_home_link_with(
            &home_rel,
            &home_rel,
            &var_home,
            uid.wrapping_add(1)
        ));
        // Non-/home path fails closed even if symlink points to var/home.
        assert!(!is_trusted_ostree_home_link_with(
            &home_rel,
            &root.join("other"),
            &var_home,
            uid
        ));

        // Absolute "/var/home"-equivalent target succeeds.
        fs::remove_file(&home_rel).unwrap();
        symlink(&var_home, &home_rel).unwrap();
        assert!(is_trusted_ostree_home_link_with(
            &home_rel, &home_rel, &var_home, uid
        ));

        // Arbitrary target fails closed.
        let evil = root.join("evil");
        fs::create_dir_all(&evil).unwrap();
        fs::remove_file(&home_rel).unwrap();
        symlink(&evil, &home_rel).unwrap();
        assert!(!is_trusted_ostree_home_link_with(
            &home_rel, &home_rel, &var_home, uid
        ));

        // If var/home itself is a symlink, fail closed.
        fs::remove_dir_all(&var_home).unwrap();
        symlink(&evil, &var_home).unwrap();
        fs::remove_file(&home_rel).unwrap();
        symlink("var/home", &home_rel).unwrap();
        assert!(!is_trusted_ostree_home_link_with(
            &home_rel, &home_rel, &var_home, uid
        ));
    }
}
