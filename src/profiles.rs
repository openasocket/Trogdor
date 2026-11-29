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
    cmd.env(account.provider.config_env(), root);
    Ok(())
}
pub fn executable(provider: Provider) -> Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let names: Vec<String> = if cfg!(windows) {
        vec![format!("{}.exe", provider.as_str())]
    } else {
        vec![provider.as_str().into()]
    };
    for dir in std::env::split_paths(&path) {
        if !dir.is_absolute() {
            continue;
        }
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if fs::metadata(&candidate)?.permissions().mode() & 0o111 == 0 {
                        continue;
                    }
                }
                return Ok(candidate);
            }
        }
    }
    bail!(
        "{} is not installed or not on PATH. Install its native CLI (Windows requires a native .exe, not a .cmd shim), then try again.",
        provider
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
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
