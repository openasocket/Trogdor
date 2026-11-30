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
    // Reject existing symlinks/reparse points at every ancestor before writes.
    for part in path.ancestors() {
        if let Ok(m) = fs::symlink_metadata(part) {
            ensure!(
                !is_link(&m),
                "Profile storage must not pass through a symbolic link."
            );
        }
    }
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

/// Selectors and injected auth from the launcher cannot override the pinned profile.
pub fn scrub_environment(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        let Some(name) = key.to_str() else { continue };
        let upper = name.to_ascii_uppercase();
        if upper.ends_with("_API_KEY")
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
            ]
            .contains(&upper.as_str())
        {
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
