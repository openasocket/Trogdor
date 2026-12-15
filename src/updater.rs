//! Fail-closed update check and opt-in install.
//!
//! [`check_for_updates`] only reads the GitHub Releases API. [`download_and_stage_update`]
//! runs when a caller asks for it and never touches `state.sqlite3`,
//! `active-defaults.json`, or account credentials.
//!
//! The macOS bundle identifier checked here is `dev.trogdor.desktop` (see
//! `scripts/bundle-macos.py`). `dev.Trogdor.Trogdor` is the Application Support
//! directory qualifier, not the signed bundle id.

use crate::profiles;
use anyhow::{Context, Result, bail, ensure};
use std::{
    cmp::Ordering,
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};

pub const MAX_RELEASE_JSON_BYTES: usize = 256 * 1024;
pub const MAX_SUMS_BYTES: usize = 256 * 1024;
pub const MAX_SUMS_SIG_BYTES: usize = 16 * 1024;
pub const MAX_BUNDLE_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_NOTES_BYTES: usize = 8 * 1024;
/// CFBundleIdentifier of the desktop app produced by `scripts/bundle-macos.py`.
pub const EXPECTED_BUNDLE_ID: &str = "dev.trogdor.desktop";
pub const DEFAULT_GITHUB_OWNER: &str = "openasocket";
pub const DEFAULT_GITHUB_REPO: &str = "Trogdor";
pub const SUMS_NAME: &str = "SHA256SUMS";
pub const SUMS_SIG_NAME: &str = "SHA256SUMS.sig";
pub const DEFAULT_RELEASE_SIGNING_KID: &str = "trogdor-release-2026-01";
pub const NO_PUBLISHED_RELEASE: &str = "No public release is available on this update channel. Draft releases and CI builds are not offered.";
const MAX_RELEASES: usize = 100;
const MAX_RELEASE_LIST_BYTES: usize = 4 * 1024 * 1024;

const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// Fits the 128 MiB archive cap at about 1 Mbit/s. A stalled read still dies
/// at [`HTTP_TIMEOUT`].
const HTTP_TOTAL: Duration = Duration::from_secs(20 * 60);
#[cfg(target_os = "macos")]
const CODESIGN_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_TAR_ENTRIES: usize = 4096;
const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
const MAX_UNCOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
const UPDATES_DIR: &str = "updates";
const USER_AGENT: &str = concat!("trogdor/", env!("CARGO_PKG_VERSION"), " (update-check)");
const DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Clone, Debug, PartialEq, Eq)]
enum PreId {
    Num(u64),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pre: Vec<PreId>,
}

impl SemVer {
    pub fn parse(input: &str) -> Result<Self> {
        ensure!(input.len() <= 128, "version is too long");
        ensure!(
            input.bytes().all(|b| b.is_ascii() && !b.is_ascii_control()),
            "version is malformed"
        );
        let stripped = input
            .strip_prefix('v')
            .or_else(|| input.strip_prefix('V'))
            .unwrap_or(input);
        ensure!(!stripped.is_empty(), "version is malformed");
        let (core_and_pre, build) = match stripped.split_once('+') {
            Some((head, build)) => (head, Some(build)),
            None => (stripped, None),
        };
        if let Some(build) = build {
            validate_build(build)?;
        }
        let (core, pre) = match core_and_pre.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (core_and_pre, None),
        };
        let mut parts = core.split('.');
        let major = parse_num(parts.next())?;
        let minor = parse_num(parts.next())?;
        let patch = parse_num(parts.next())?;
        ensure!(parts.next().is_none(), "version is malformed");
        let pre = match pre {
            Some(pre) => parse_pre(pre)?,
            None => Vec::new(),
        };
        Ok(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }

    pub fn is_release_candidate(&self) -> bool {
        matches!(self.pre.as_slice(), [PreId::Text(label), PreId::Num(n)] if label == "rc" && *n > 0)
    }
}

impl std::fmt::Display for SemVer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            f.write_str("-")?;
            for (index, id) in self.pre.iter().enumerate() {
                if index > 0 {
                    f.write_str(".")?;
                }
                match id {
                    PreId::Num(n) => write!(f, "{n}")?,
                    PreId::Text(text) => f.write_str(text)?,
                }
            }
        }
        Ok(())
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| cmp_pre(&self.pre, &other.pre))
    }
}

fn cmp_pre(left: &[PreId], right: &[PreId]) -> Ordering {
    match (left.is_empty(), right.is_empty()) {
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => {
            for (a, b) in left.iter().zip(right.iter()) {
                let ord = cmp_pre_id(a, b);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            left.len().cmp(&right.len())
        }
    }
}

fn cmp_pre_id(left: &PreId, right: &PreId) -> Ordering {
    match (left, right) {
        (PreId::Num(a), PreId::Num(b)) => a.cmp(b),
        (PreId::Text(a), PreId::Text(b)) => a.cmp(b),
        (PreId::Num(_), PreId::Text(_)) => Ordering::Less,
        (PreId::Text(_), PreId::Num(_)) => Ordering::Greater,
    }
}

fn parse_num(raw: Option<&str>) -> Result<u64> {
    let raw = raw.context("version is malformed")?;
    ensure!(
        !raw.is_empty() && raw.len() <= 20 && raw.bytes().all(|b| b.is_ascii_digit()),
        "version is malformed"
    );
    ensure!(
        raw.len() == 1 || !raw.starts_with('0'),
        "version is malformed"
    );
    raw.parse::<u64>().context("version is malformed")
}

fn parse_pre(pre: &str) -> Result<Vec<PreId>> {
    ensure!(!pre.is_empty() && pre.len() <= 64, "version is malformed");
    let mut ids = Vec::new();
    for part in pre.split('.') {
        ensure!(
            !part.is_empty()
                && part.len() <= 32
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "version is malformed"
        );
        if part.bytes().all(|b| b.is_ascii_digit()) {
            ensure!(
                part.len() == 1 || !part.starts_with('0'),
                "version is malformed"
            );
            ids.push(PreId::Num(
                part.parse::<u64>().context("version is malformed")?,
            ));
        } else {
            ids.push(PreId::Text(part.to_string()));
        }
        ensure!(ids.len() <= 8, "version is malformed");
    }
    Ok(ids)
}

fn validate_build(build: &str) -> Result<()> {
    ensure!(
        !build.is_empty() && build.len() <= 64,
        "version is malformed"
    );
    ensure!(
        build
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            && !build.starts_with('.')
            && !build.ends_with('.')
            && !build.contains(".."),
        "version is malformed"
    );
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformTarget {
    os: String,
    arch: String,
}

impl PlatformTarget {
    pub fn current() -> Self {
        let os = match std::env::consts::OS {
            "macos" | "linux" | "windows" => std::env::consts::OS.to_string(),
            _ => "unsupported".to_string(),
        };
        let arch = match std::env::consts::ARCH {
            "aarch64" | "arm64" => "arm64".to_string(),
            "x86_64" => "x86_64".to_string(),
            _ => "unsupported".to_string(),
        };
        Self { os, arch }
    }

    pub fn new(os: &str, arch: &str) -> Result<Self> {
        let os = match os {
            "macos" | "linux" | "windows" => os.to_string(),
            _ => bail!("unsupported operating system"),
        };
        let arch = match arch {
            "arm64" | "aarch64" => "arm64".to_string(),
            "x86_64" => "x86_64".to_string(),
            _ => bail!("unsupported architecture"),
        };
        Ok(Self { os, arch })
    }

    pub fn os(&self) -> &str {
        &self.os
    }

    pub fn arch(&self) -> &str {
        &self.arch
    }

    pub fn slug(&self) -> String {
        format!("{}-{}", self.os, self.arch)
    }
}

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Rc,
}

impl UpdateChannel {
    pub fn allows(self, version: &SemVer) -> bool {
        !version.is_prerelease() || (self == Self::Rc && version.is_release_candidate())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateConfig {
    owner: String,
    repo: String,
    current: SemVer,
    target: PlatformTarget,
    channel: UpdateChannel,
}

impl UpdateConfig {
    pub fn builtin() -> Self {
        let (owner, repo) =
            parse_allowed_repository(env!("CARGO_PKG_REPOSITORY")).unwrap_or_else(|| {
                (
                    DEFAULT_GITHUB_OWNER.to_string(),
                    DEFAULT_GITHUB_REPO.to_string(),
                )
            });
        let current = SemVer::parse(env!("CARGO_PKG_VERSION")).unwrap_or(SemVer {
            major: 0,
            minor: 1,
            patch: 0,
            pre: Vec::new(),
        });
        Self {
            owner,
            repo,
            current,
            target: PlatformTarget::current(),
            channel: UpdateChannel::default(),
        }
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }

    pub fn current(&self) -> &SemVer {
        &self.current
    }

    pub fn target(&self) -> &PlatformTarget {
        &self.target
    }

    pub fn channel(&self) -> UpdateChannel {
        self.channel
    }

    pub fn with_channel(mut self, channel: UpdateChannel) -> Self {
        self.channel = channel;
        self
    }

    pub fn with_current(mut self, version: SemVer) -> Self {
        self.current = version;
        self
    }

    pub fn with_target(mut self, os: &str, arch: &str) -> Result<Self> {
        self.target = PlatformTarget::new(os, arch)?;
        Ok(self)
    }
}

fn parse_allowed_repository(repository: &str) -> Option<(String, String)> {
    if repository.len() > 256
        || repository
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let url = reqwest::Url::parse(repository).ok()?;
    if url.scheme() != "https" || url.host_str() != Some("github.com") {
        return None;
    }
    if !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return None;
    }
    if url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let mut segments = url.path_segments()?;
    let owner = segments.next()?;
    let repo_raw = segments.next()?;
    if segments.next().is_some() {
        return None;
    }
    let repo = repo_raw.strip_suffix(".git").unwrap_or(repo_raw);
    if !github_name_ok(owner) || !github_name_ok(repo) {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}

fn github_name_ok(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 100
        && bytes
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        && !name.starts_with('.')
        && !name.starts_with('-')
        && !name.ends_with('.')
        && !name.contains("..")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: SemVer,
    pub tag: String,
    pub html_url: String,
    pub notes: String,
    pub asset: UpdateAsset,
    pub sums: UpdateAsset,
    pub sums_sig: UpdateAsset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheckState {
    Idle,
    Checking,
    UpToDate,
    NoPublishedRelease,
    Available(Box<UpdateInfo>),
    Installing,
    ReadyToRelaunch,
    Error(String),
}

impl UpdateCheckState {
    pub fn update(&self) -> Option<&UpdateInfo> {
        match self {
            Self::Available(info) => Some(info),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallOutcome {
    ReadyToRelaunch,
    NeedsManualInstall {
        verified_archive: PathBuf,
        release_page: String,
    },
}

pub fn platform_asset_name(version: &SemVer, target: &PlatformTarget) -> String {
    format!("trogdor-{version}-{}.tar.gz", target.slug())
}

pub fn public_error(err: &anyhow::Error) -> String {
    let clean = sanitize_release_notes(&err.to_string());
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return "Update check failed.".to_string();
    }
    if clean.len() <= 240 {
        clean
    } else {
        let mut end = 240;
        while !clean.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &clean[..end])
    }
}

pub fn sanitize_release_notes(body: &str) -> String {
    let mut out = String::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' || c == '\u{9b}' {
            skip_ansi(&mut chars, c == '\u{9b}');
            continue;
        }
        if matches!(
            c,
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}'
        ) {
            continue;
        }
        if c == '\n' || c == '\t' {
            out.push(c);
        } else if c.is_control() || c == '\u{7f}' {
            continue;
        } else {
            out.push(c);
        }
        if out.len() >= MAX_NOTES_BYTES {
            while out.len() > MAX_NOTES_BYTES {
                out.pop();
            }
            break;
        }
    }
    out
}

fn skip_ansi(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, already_csi: bool) {
    let kind = if already_csi {
        '['
    } else {
        match chars.next() {
            Some(c) => c,
            None => return,
        }
    };
    match kind {
        '[' => {
            for _ in 0..48 {
                match chars.next() {
                    Some(c) if ('@'..='~').contains(&c) => break,
                    Some(_) => continue,
                    None => break,
                }
            }
        }
        ']' => {
            for _ in 0..256 {
                match chars.next() {
                    Some('\u{7}') => break,
                    Some('\u{1b}') => {
                        if chars.peek() == Some(&'\\') {
                            chars.next();
                        }
                        break;
                    }
                    Some(_) => continue,
                    None => break,
                }
            }
        }
        _ => {}
    }
}

pub fn releases_latest_url(config: &UpdateConfig) -> Result<reqwest::Url> {
    ensure!(
        github_name_ok(&config.owner) && github_name_ok(&config.repo),
        "Update check failed."
    );
    let url = reqwest::Url::parse(&format!(
        "https://api.github.com/repos/{}/{}/releases/latest",
        config.owner, config.repo
    ))
    .context("Update check failed.")?;
    ensure!(url.scheme() == "https", "Update check failed.");
    ensure!(
        url.host_str() == Some("api.github.com"),
        "Update check failed."
    );
    ensure!(
        url.path() == format!("/repos/{}/{}/releases/latest", config.owner, config.repo),
        "Update check failed."
    );
    ensure!(
        url.username().is_empty() && url.password().is_none() && url.query().is_none(),
        "Update check failed."
    );
    Ok(url)
}

pub fn validate_release_page_url(raw: &str, config: &UpdateConfig) -> Result<String> {
    ensure!(raw.len() <= 2048, "Release page URL is not allowed.");
    ensure!(
        raw.starts_with("https://github.com/"),
        "Release page URL is not allowed."
    );
    ensure!(
        !raw.chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\'),
        "Release page URL is not allowed."
    );
    let url = reqwest::Url::parse(raw).context("Release page URL is not allowed.")?;
    ensure!(url.scheme() == "https", "Release page URL is not allowed.");
    ensure!(
        url.host_str() == Some("github.com"),
        "Release page URL is not allowed."
    );
    ensure!(
        url.username().is_empty() && url.password().is_none() && url.port().is_none(),
        "Release page URL is not allowed."
    );
    ensure!(
        url.query().is_none() && url.fragment().is_none(),
        "Release page URL is not allowed."
    );
    let prefix = format!("/{}/{}/releases/", config.owner, config.repo);
    ensure!(
        url.path().starts_with(&prefix),
        "Release page URL is not allowed."
    );
    ensure!(
        !url.path().split('/').any(|segment| segment == ".."),
        "Release page URL is not allowed."
    );
    let normalized = url.to_string();
    ensure!(
        normalized.starts_with("https://github.com/"),
        "Release page URL is not allowed."
    );
    Ok(normalized)
}

pub fn validate_asset_url(
    raw: &str,
    config: &UpdateConfig,
    version: &SemVer,
    filename: &str,
) -> Result<reqwest::Url> {
    ensure!(raw.len() <= 2048, "Release asset URL is not allowed.");
    ensure!(
        safe_asset_name(filename),
        "Release archive name is not allowed."
    );
    ensure!(
        !raw.chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\'),
        "Release asset URL is not allowed."
    );
    let url = reqwest::Url::parse(raw).context("Release asset URL is not allowed.")?;
    classify_download_url(&url)
        .map_err(|_| anyhow::anyhow!("Release asset URL is not allowed."))?;
    ensure!(
        url.host_str() == Some("github.com"),
        "Release asset URL is not allowed."
    );
    ensure!(
        url.query().is_none() && url.fragment().is_none(),
        "Release asset URL is not allowed."
    );
    let prefix = format!("/{}/{}/releases/download/", config.owner, config.repo);
    let suffix = format!("/{filename}");
    let tag = url
        .path()
        .strip_prefix(&prefix)
        .and_then(|rest| rest.strip_suffix(&suffix))
        .context("Release asset URL is not allowed.")?;
    ensure!(
        !tag.is_empty()
            && tag.len() <= 128
            && !tag.contains('/')
            && !tag.contains('\\')
            && !tag.contains("..")
            && !tag.chars().any(|c| c.is_control() || c.is_whitespace()),
        "Release asset URL is not allowed."
    );
    ensure!(
        SemVer::parse(tag).ok().as_ref() == Some(version),
        "Release asset URL is not allowed."
    );
    Ok(url)
}

fn classify_download_url(url: &reqwest::Url) -> Result<(), &'static str> {
    if url.scheme() != "https" {
        return Err("download scheme is not allowed");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("download credentials are not allowed");
    }
    if matches!(url.port(), Some(port) if port != 443) {
        return Err("download port is not allowed");
    }
    let Some(host) = url.host_str() else {
        return Err("download host is not allowed");
    };
    if !DOWNLOAD_HOSTS.contains(&host) || host.parse::<std::net::IpAddr>().is_ok() {
        return Err("download host is not allowed");
    }
    let path = url.path();
    if path.contains('\\') || path.split('/').any(|segment| segment == "..") {
        return Err("download path is not allowed");
    }
    if url.query().is_some() && host == "github.com" {
        return Err("download query is not allowed");
    }
    if let Some(query) = url.query()
        && (query.len() > 4096 || query.chars().any(|c| !c.is_ascii() || c.is_control()))
    {
        return Err("download query is not allowed");
    }
    if url
        .as_str()
        .chars()
        .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("download url is not allowed");
    }
    Ok(())
}

fn safe_asset_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && bytes
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sha256Sums {
    entries: std::collections::BTreeMap<String, [u8; 32]>,
}

impl Sha256Sums {
    pub fn parse(text: &str) -> Result<Self> {
        ensure!(text.len() <= MAX_SUMS_BYTES, "Checksum file is too large.");
        ensure!(
            !text.chars().any(|c| c == '\0'),
            "Checksum file is not valid text."
        );
        let mut entries = std::collections::BTreeMap::new();
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.is_empty() {
                continue;
            }
            let (hex, name) = split_sums_line(line)?;
            let digest = decode_hex32(hex)?;
            ensure!(
                entries.insert(name.to_string(), digest).is_none(),
                "Checksum file repeats an entry."
            );
            ensure!(entries.len() <= 64, "Checksum file is too large.");
        }
        ensure!(!entries.is_empty(), "Checksum file is empty.");
        Ok(Self { entries })
    }

    pub fn verify_file(&self, filename: &str, path: &Path) -> Result<()> {
        let Some(expected) = self.entries.get(filename) else {
            bail!("Checksum file has no entry for the release archive.");
        };
        let digest = sha256_file(path, MAX_BUNDLE_BYTES as u64)?;
        ensure!(
            digests_match(expected, &digest),
            "Release archive checksum did not match."
        );
        Ok(())
    }
}

fn split_sums_line(line: &str) -> Result<(&str, &str)> {
    let bytes = line.as_bytes();
    ensure!(
        bytes.len() > 66
            && line.is_char_boundary(64)
            && bytes[..64].iter().all(u8::is_ascii_hexdigit),
        "Checksum file is not valid text."
    );
    let hex = &line[..64];
    let rest = &line[64..];
    let name = rest
        .strip_prefix("  ")
        .or_else(|| rest.strip_prefix(" *"))
        .context("Checksum file is not valid text.")?;
    ensure!(safe_asset_name(name), "Checksum file is not valid text.");
    Ok((hex, name))
}

/// Pinned Ed25519 release-manifest verifying key (`kid` -> 32-byte raw Ed25519 public key).
///
/// Key rotation table & procedure:
/// 1. Generate a new offline Ed25519 signing key (`openssl genpkey -algorithm ED25519`).
/// 2. Append the new `(kid, public_key)` entry to [`BUILTIN_RELEASE_VERIFYING_KEYS`] alongside the
///    prior active key for one cutover release so existing installations verify the new release.
/// 3. Update GitHub Actions secret `TROGDOR_RELEASE_SIGNING_KEY` (`<kid>:<base64-seed>`), and optionally
///    `TROGDOR_RELEASE_SIGNING_PUBKEY` (`<kid>:<base64-pubkey>[,<old-kid>:<base64-pubkey>]`) for custom builds.
/// 4. Remove retired or compromised `kid` entries in the following release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseVerifyingKey {
    pub kid: String,
    pub public_key: [u8; 32],
}

impl ReleaseVerifyingKey {
    pub fn new(kid: &str, public_key: [u8; 32]) -> Result<Self> {
        ensure!(safe_key_id(kid), "Release signing key ID is invalid.");
        Ok(Self {
            kid: kid.to_string(),
            public_key,
        })
    }
}

const BUILTIN_RELEASE_VERIFYING_KEYS: &[(&str, [u8; 32])] = &[(
    DEFAULT_RELEASE_SIGNING_KID,
    [
        0xc9, 0xa0, 0x28, 0xd6, 0xd0, 0xf5, 0xd5, 0xe9, 0x19, 0x51, 0xa6, 0x7b, 0x10, 0xeb, 0x77,
        0xab, 0xfb, 0x28, 0xb5, 0x52, 0xdf, 0xd9, 0xfe, 0x09, 0xaf, 0xf9, 0xfa, 0x55, 0x7e, 0x9d,
        0x0b, 0xdb,
    ],
)];

fn safe_key_id(kid: &str) -> bool {
    let bytes = kid.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !kid.starts_with('.')
        && !kid.ends_with('.')
}

pub fn parse_release_verifying_keys(spec: &str) -> Result<Vec<ReleaseVerifyingKey>> {
    use base64::Engine as _;
    let trimmed = spec.trim();
    ensure!(
        !trimmed.is_empty(),
        "Release verifying public key configuration is empty."
    );
    let mut keys = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for entry in trimmed.split(',') {
        let entry = entry.trim();
        ensure!(
            !entry.is_empty(),
            "Release verifying public key entry is empty."
        );
        let (kid, raw_key) = match entry.split_once(':') {
            Some((k, v)) => (k.trim(), v.trim()),
            None => (DEFAULT_RELEASE_SIGNING_KID, entry),
        };
        ensure!(safe_key_id(kid), "Release signing key ID is invalid.");
        ensure!(
            seen.insert(kid.to_string()),
            "Duplicate release signing key ID."
        );
        let decoded = if raw_key.len() == 64 && raw_key.bytes().all(|b| b.is_ascii_hexdigit()) {
            decode_hex32(raw_key)?.to_vec()
        } else {
            base64::engine::general_purpose::STANDARD
                .decode(raw_key)
                .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(raw_key))
                .context("Release verifying public key is not valid Base64 or hex.")?
        };
        ensure!(
            decoded.len() == 32,
            "Release verifying Ed25519 public key must be 32 bytes."
        );
        let mut public_key = [0u8; 32];
        public_key.copy_from_slice(&decoded);
        keys.push(ReleaseVerifyingKey::new(kid, public_key)?);
    }
    Ok(keys)
}

pub fn configured_release_verifying_keys() -> Result<Vec<ReleaseVerifyingKey>> {
    if let Some(raw) = option_env!("TROGDOR_RELEASE_SIGNING_PUBKEY") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return parse_release_verifying_keys(trimmed);
        }
    }
    BUILTIN_RELEASE_VERIFYING_KEYS
        .iter()
        .map(|(kid, pk)| ReleaseVerifyingKey::new(kid, *pk))
        .collect()
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct SumsSignatureEnvelope {
    v: u32,
    alg: String,
    kid: String,
    sig: String,
}

pub fn verify_sums_signature(sums_bytes: &[u8], sig_envelope_bytes: &[u8]) -> Result<()> {
    let keys = configured_release_verifying_keys()?;
    verify_sums_signature_with_keys(sums_bytes, sig_envelope_bytes, &keys)
}

pub fn verify_sums_signature_with_keys(
    sums_bytes: &[u8],
    sig_envelope_bytes: &[u8],
    keys: &[ReleaseVerifyingKey],
) -> Result<()> {
    use base64::Engine as _;
    ensure!(!sums_bytes.is_empty(), "Checksum file is empty.");
    ensure!(
        sums_bytes.len() <= MAX_SUMS_BYTES,
        "Checksum file is too large."
    );
    ensure!(
        !sig_envelope_bytes.is_empty(),
        "Checksum signature file is empty."
    );
    ensure!(
        sig_envelope_bytes.len() <= MAX_SUMS_SIG_BYTES,
        "Checksum signature file is too large."
    );
    ensure!(
        !keys.is_empty(),
        "No trusted release verifying keys are configured."
    );
    let mut seen_kids = std::collections::BTreeSet::new();
    for key in keys {
        ensure!(
            safe_key_id(&key.kid) && seen_kids.insert(key.kid.as_str()),
            "Release verifying key table is invalid."
        );
    }
    let text = std::str::from_utf8(sig_envelope_bytes)
        .context("Checksum signature file is not valid UTF-8.")?;
    ensure!(
        !text.contains('\0'),
        "Checksum signature file is malformed."
    );
    let env: SumsSignatureEnvelope =
        serde_json::from_str(text).context("Checksum signature envelope is invalid JSON.")?;
    ensure!(
        env.v == 1,
        "Unsupported checksum signature envelope version."
    );
    ensure!(
        env.alg == "Ed25519",
        "Unsupported checksum signature algorithm."
    );
    ensure!(
        safe_key_id(&env.kid),
        "Checksum signature key ID is invalid."
    );
    let Some(verifying_key) = keys.iter().find(|k| k.kid == env.kid) else {
        bail!("Checksum signature key ID is not trusted.");
    };
    let sig_raw = base64::engine::general_purpose::STANDARD
        .decode(env.sig.trim())
        .context("Checksum signature payload is not valid Base64.")?;
    ensure!(
        sig_raw.len() == 64,
        "Checksum Ed25519 signature must be 64 bytes."
    );
    let public_key = ring::signature::UnparsedPublicKey::new(
        &ring::signature::ED25519,
        verifying_key.public_key,
    );
    public_key
        .verify(sums_bytes, &sig_raw)
        .map_err(|_| anyhow::anyhow!("Checksum manifest signature verification failed."))?;
    Ok(())
}

fn digests_match(expected: &[u8; 32], actual: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (left, right) in expected.iter().zip(actual.iter()) {
        diff |= left ^ right;
    }
    diff == 0
}

fn decode_hex32(hex: &str) -> Result<[u8; 32]> {
    ensure!(hex.len() == 64, "Checksum file is not valid text.");
    let mut out = [0u8; 32];
    let bytes = hex.as_bytes();
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = (hex_nibble(bytes[index * 2])? << 4) | hex_nibble(bytes[index * 2 + 1])?;
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => bail!("Checksum file is not valid text."),
    }
}

fn sha256_file(path: &Path, limit: u64) -> Result<[u8; 32]> {
    let meta = fs::symlink_metadata(path).context("Could not read the staged update.")?;
    ensure!(
        meta.is_file() && !profiles::is_link(&meta),
        "Staged update is not a regular file."
    );
    ensure!(meta.len() <= limit, "Update download is too large.");
    let mut file = open_private_file(path)?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = file
            .read(&mut buf)
            .context("Could not read the staged update.")?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        ensure!(total <= limit, "Update download is too large.");
        ctx.update(&buf[..read]);
    }
    let digest = ctx.finish();
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_ref());
    Ok(out)
}

#[derive(serde::Deserialize)]
struct ReleaseDoc {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    assets: Vec<AssetDoc>,
}

#[derive(serde::Deserialize)]
struct AssetDoc {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
}

pub fn parse_latest_release(bytes: &[u8], config: &UpdateConfig) -> Result<UpdateCheckState> {
    ensure!(
        bytes.len() <= MAX_RELEASE_JSON_BYTES,
        "Release response is too large."
    );
    let doc: ReleaseDoc = serde_json::from_slice(bytes).context("Release response is invalid.")?;
    let version = SemVer::parse(&doc.tag_name)?;
    if !release_allowed(&doc, &version, config) {
        return Ok(UpdateCheckState::NoPublishedRelease);
    }
    parse_release_doc(doc, version, config)
}

fn release_allowed(doc: &ReleaseDoc, version: &SemVer, config: &UpdateConfig) -> bool {
    !doc.draft && config.channel.allows(version) && doc.prerelease == version.is_prerelease()
}

/// Select by semantic version, never GitHub list order. The RC channel includes
/// stable releases so a candidate can graduate to its final release.
pub fn parse_release_list(bytes: &[u8], config: &UpdateConfig) -> Result<UpdateCheckState> {
    ensure!(
        bytes.len() <= MAX_RELEASE_LIST_BYTES,
        "Release response is too large."
    );
    let docs: Vec<ReleaseDoc> =
        serde_json::from_slice(bytes).context("Release response is invalid.")?;
    ensure!(docs.len() <= MAX_RELEASES, "Release response is too large.");
    let newest = docs
        .into_iter()
        .filter_map(|doc| {
            let version = SemVer::parse(&doc.tag_name).ok()?;
            release_allowed(&doc, &version, config).then_some((version, doc))
        })
        .max_by(|(a, _), (b, _)| a.cmp(b));
    match newest {
        Some((version, doc)) => parse_release_doc(doc, version, config),
        None => Ok(UpdateCheckState::NoPublishedRelease),
    }
}

fn parse_release_doc(
    doc: ReleaseDoc,
    version: SemVer,
    config: &UpdateConfig,
) -> Result<UpdateCheckState> {
    ensure!(doc.assets.len() <= 64, "Release response is invalid.");
    ensure!(doc.tag_name.len() <= 128, "Release response is invalid.");
    let html_url = validate_release_page_url(&doc.html_url, config)?;
    let notes = sanitize_release_notes(doc.body.as_deref().unwrap_or(""));
    if version <= config.current {
        return Ok(UpdateCheckState::UpToDate);
    }
    let asset_name = platform_asset_name(&version, &config.target);
    let asset = find_asset(
        &doc.assets,
        &asset_name,
        "No verified archive is published for this platform.",
    )?;
    let sums = find_asset(
        &doc.assets,
        SUMS_NAME,
        "No checksum file is published for this release.",
    )?;
    let sums_sig = find_asset(
        &doc.assets,
        SUMS_SIG_NAME,
        "No checksum signature is published for this release.",
    )?;
    let asset_url = validate_asset_url(&asset.browser_download_url, config, &version, &asset_name)?;
    let sums_url = validate_asset_url(&sums.browser_download_url, config, &version, SUMS_NAME)?;
    let sums_sig_url = validate_asset_url(
        &sums_sig.browser_download_url,
        config,
        &version,
        SUMS_SIG_NAME,
    )?;
    Ok(UpdateCheckState::Available(Box::new(UpdateInfo {
        version,
        tag: doc.tag_name,
        html_url,
        notes,
        asset: UpdateAsset {
            name: asset_name,
            url: asset_url.to_string(),
            size: bounded_size(asset.size, MAX_BUNDLE_BYTES as u64)?,
        },
        sums: UpdateAsset {
            name: SUMS_NAME.to_string(),
            url: sums_url.to_string(),
            size: bounded_size(sums.size, MAX_SUMS_BYTES as u64)?,
        },
        sums_sig: UpdateAsset {
            name: SUMS_SIG_NAME.to_string(),
            url: sums_sig_url.to_string(),
            size: bounded_size(sums_sig.size, MAX_SUMS_SIG_BYTES as u64)?,
        },
    })))
}

fn find_asset<'a>(
    assets: &'a [AssetDoc],
    name: &str,
    missing: &'static str,
) -> Result<&'a AssetDoc> {
    let mut found = None;
    for asset in assets {
        if asset.name == name {
            ensure!(found.is_none(), "Release response is invalid.");
            found = Some(asset);
        }
    }
    found.context(missing)
}

fn bounded_size(size: Option<u64>, limit: u64) -> Result<u64> {
    let size = size.context("Release response is invalid.")?;
    ensure!(size > 0 && size <= limit, "Release response is too large.");
    Ok(size)
}

pub async fn check_for_updates(config: &UpdateConfig) -> UpdateCheckState {
    match fetch_release(config).await {
        Ok(state) => state,
        Err(err) => UpdateCheckState::Error(public_error(&err)),
    }
}

async fn fetch_release(config: &UpdateConfig) -> Result<UpdateCheckState> {
    let mut url = releases_latest_url(config)?;
    if config.channel == UpdateChannel::Rc {
        url.set_path(&format!("/repos/{}/{}/releases", config.owner, config.repo));
        url.set_query(Some("per_page=100"));
    }
    let client = api_client()?;
    let response = client
        .get(url)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .send()
        .await
        .map_err(|_| {
            anyhow::anyhow!("Could not reach GitHub. Check your connection and try again.")
        })?;
    let status = response.status();
    if let Some(state) = release_http_state(status.as_u16(), response.headers())? {
        return Ok(state);
    }
    let final_url = response.url().clone();
    ensure!(
        final_url.scheme() == "https" && final_url.host_str() == Some("api.github.com"),
        "Update check failed."
    );
    if config.channel == UpdateChannel::Rc {
        let bytes = read_response(response, MAX_RELEASE_LIST_BYTES).await?;
        parse_release_list(&bytes, config)
    } else {
        let bytes = read_response(response, MAX_RELEASE_JSON_BYTES).await?;
        parse_latest_release(&bytes, config)
    }
}

fn release_http_state(
    status: u16,
    headers: &reqwest::header::HeaderMap,
) -> Result<Option<UpdateCheckState>> {
    match status {
        200 => Ok(None),
        404 => Ok(Some(UpdateCheckState::NoPublishedRelease)),
        429 => bail!("GitHub temporarily limited update checks. Try again later."),
        403 if headers
            .get("x-ratelimit-remaining")
            .is_some_and(|v| v == "0") =>
        {
            bail!("GitHub temporarily limited update checks. Try again later.")
        }
        _ => bail!("Update check failed (HTTP {status}). Try again later."),
    }
}

pub async fn download_and_stage_update(
    config: &UpdateConfig,
    info: &UpdateInfo,
    data_dir: &Path,
) -> Result<InstallOutcome> {
    ensure!(
        config.channel.allows(&info.version),
        "Release is not allowed on this update channel."
    );
    ensure!(
        info.version > config.current,
        "Refusing to install a release that is not newer."
    );
    let asset_name = platform_asset_name(&info.version, &config.target);
    ensure!(
        info.asset.name == asset_name
            && info.sums.name == SUMS_NAME
            && info.sums_sig.name == SUMS_SIG_NAME,
        "Release archive name is not the expected platform asset."
    );
    ensure!(
        info.asset.size > 0 && info.asset.size <= MAX_BUNDLE_BYTES as u64,
        "Release archive is too large."
    );
    ensure!(
        info.sums.size > 0 && info.sums.size <= MAX_SUMS_BYTES as u64,
        "Checksum file is too large."
    );
    ensure!(
        info.sums_sig.size > 0 && info.sums_sig.size <= MAX_SUMS_SIG_BYTES as u64,
        "Checksum signature file is too large."
    );
    validate_asset_url(&info.asset.url, config, &info.version, &asset_name)?;
    validate_asset_url(&info.sums.url, config, &info.version, SUMS_NAME)?;
    validate_asset_url(&info.sums_sig.url, config, &info.version, SUMS_SIG_NAME)?;
    let release_page = validate_release_page_url(&info.html_url, config)?;
    let stage = prepare_stage(data_dir)?;
    let sums_path = stage.path.join(SUMS_NAME);
    let sums_sig_path = stage.path.join(SUMS_SIG_NAME);
    let archive_path = stage.path.join(&asset_name);
    download_to_file(&info.sums.url, &sums_path, MAX_SUMS_BYTES).await?;
    download_to_file(&info.sums_sig.url, &sums_sig_path, MAX_SUMS_SIG_BYTES).await?;
    download_to_file(&info.asset.url, &archive_path, MAX_BUNDLE_BYTES).await?;
    verify_staged_pair(&sums_path, &sums_sig_path, &archive_path, &asset_name)?;
    if try_in_place_install(&archive_path).await? {
        return Ok(InstallOutcome::ReadyToRelaunch);
    }
    let verified_archive = publish_verified(&archive_path, &stage.updates, &asset_name)?;
    Ok(InstallOutcome::NeedsManualInstall {
        verified_archive,
        release_page,
    })
}

fn verify_staged_pair(
    sums_path: &Path,
    sums_sig_path: &Path,
    archive_path: &Path,
    asset_name: &str,
) -> Result<()> {
    let keys = configured_release_verifying_keys()?;
    verify_staged_manifest_with_keys(sums_path, sums_sig_path, archive_path, asset_name, &keys)
}

pub fn verify_staged_manifest_with_keys(
    sums_path: &Path,
    sums_sig_path: &Path,
    archive_path: &Path,
    asset_name: &str,
    keys: &[ReleaseVerifyingKey],
) -> Result<()> {
    let sums_bytes = read_limited_file(sums_path, MAX_SUMS_BYTES)?;
    let sig_bytes = read_limited_file(sums_sig_path, MAX_SUMS_SIG_BYTES)?;
    verify_sums_signature_with_keys(&sums_bytes, &sig_bytes, keys)?;
    let text = std::str::from_utf8(&sums_bytes).context("Checksum file is not valid text.")?;
    let sums = Sha256Sums::parse(text)?;
    sums.verify_file(asset_name, archive_path)
}

struct StageDir {
    updates: PathBuf,
    path: PathBuf,
    armed: bool,
}

impl Drop for StageDir {
    fn drop(&mut self) {
        if self.armed {
            let _ = remove_tree(&self.path);
        }
    }
}

fn prepare_stage(data_dir: &Path) -> Result<StageDir> {
    ensure!(data_dir.is_absolute(), "Data directory must be absolute.");
    profiles::reject_symlink_ancestors(data_dir, "Data directory")?;
    let data_meta = fs::symlink_metadata(data_dir).context("Could not stage the update.")?;
    ensure!(
        data_meta.is_dir() && !profiles::is_link(&data_meta),
        "Data directory is not a real directory."
    );
    let updates = data_dir.join(UPDATES_DIR);
    create_private_dir(&updates)?;
    let path = updates.join(format!("stage-{}", uuid::Uuid::new_v4().simple()));
    create_private_dir(&path)?;
    ensure!(
        path.starts_with(&updates) && path != updates && path != data_dir,
        "Staging directory escaped the data directory."
    );
    Ok(StageDir {
        updates,
        path,
        armed: true,
    })
}

fn publish_verified(archive: &Path, updates: &Path, filename: &str) -> Result<PathBuf> {
    ensure!(
        safe_asset_name(filename),
        "Release archive name is not allowed."
    );
    let verified = updates.join("verified");
    create_private_dir(&verified)?;
    let dest = verified.join(filename);
    ensure!(
        dest.parent() == Some(verified.as_path()),
        "Release archive name is not allowed."
    );
    if let Ok(meta) = fs::symlink_metadata(&dest) {
        ensure!(
            !profiles::is_link(&meta) && meta.is_file(),
            "Refusing to replace an unexpected update file."
        );
        fs::remove_file(&dest).context("Could not stage the update.")?;
    }
    fs::rename(archive, &dest).context("Could not stage the update.")?;
    Ok(dest)
}

async fn try_in_place_install(archive: &Path) -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        let Some(dest) = in_place_install_target() else {
            return Ok(false);
        };
        match install_into(archive, &dest).await {
            Ok(()) => Ok(true),
            Err(err) if is_exdev(&err) => Ok(false),
            Err(err) => Err(err),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = archive;
        Ok(false)
    }
}

#[cfg(target_os = "macos")]
fn is_exdev(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::CrossesDevices)
    })
}

pub fn in_place_install_target() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        macos_install_target()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
fn macos_install_target() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if profiles::reject_symlink_ancestors(&exe, "Running executable").is_err() {
        return None;
    }
    let app = app_bundle_of(&exe)?;
    if !approved_app_location(&app) {
        return None;
    }
    if profiles::reject_symlink_ancestors(&app, "Installed app").is_err() {
        return None;
    }
    let meta = fs::symlink_metadata(&app).ok()?;
    if profiles::is_link(&meta) || !meta.is_dir() {
        return None;
    }
    let parent = app.parent()?;
    if !dir_writable(parent) {
        return None;
    }
    Some(app)
}

#[cfg(target_os = "macos")]
fn app_bundle_of(exe: &Path) -> Option<PathBuf> {
    let comps: Vec<_> = exe.components().collect();
    if comps.len() < 4 {
        return None;
    }
    let n = comps.len();
    match (comps[n - 4], comps[n - 3], comps[n - 2], comps[n - 1]) {
        (
            Component::Normal(app),
            Component::Normal(contents),
            Component::Normal(macos),
            Component::Normal(bin),
        ) if app == "Trogdor.app"
            && contents == "Contents"
            && macos == "MacOS"
            && (bin == "trogdor-desktop" || bin == "trogdor") =>
        {
            Some(comps[..n - 3].iter().collect())
        }
        _ => None,
    }
}

#[cfg(target_os = "macos")]
fn approved_app_location(app: &Path) -> bool {
    let Some(parent) = app.parent() else {
        return false;
    };
    if parent == Path::new("/Applications") {
        return true;
    }
    crate::shim::os_home_dir().is_some_and(|home| parent == home.join("Applications"))
}

#[cfg(target_os = "macos")]
fn dir_writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    unsafe { libc::access(bytes.as_ptr().cast(), libc::W_OK) == 0 }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodesignMetadata {
    pub identifier: String,
    pub team_identifier: Option<String>,
    pub developer_id_authorities: Vec<String>,
    pub is_adhoc: bool,
}

pub fn validate_apple_team_id(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure!(
        trimmed.len() == 10
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()),
        "Apple Developer Team Identifier must be 10 uppercase ASCII alphanumeric characters."
    );
    Ok(trimmed.to_string())
}

pub fn designated_requirement_for_team(team_id: &str) -> Result<String> {
    let team = validate_apple_team_id(team_id)?;
    Ok(format!(
        "anchor apple generic and identifier \"{EXPECTED_BUNDLE_ID}\" and certificate leaf[subject.OU] = \"{team}\""
    ))
}

pub fn parse_codesign_metadata(stderr: &str) -> Result<CodesignMetadata> {
    let mut identifier = None;
    let mut team_identifier = None;
    let mut saw_team_line = false;
    let mut developer_id_authorities = Vec::new();
    let mut is_adhoc = false;
    for line in stderr.lines() {
        let trimmed = line.trim();
        if trimmed == "Signature=adhoc"
            || (trimmed.starts_with("CodeDirectory ") && trimmed.contains("(adhoc)"))
        {
            is_adhoc = true;
        } else if let Some(rest) = trimmed.strip_prefix("Identifier=") {
            let id = rest.trim();
            ensure!(identifier.is_none(), "Ambiguous code signature identifier.");
            ensure!(
                id == EXPECTED_BUNDLE_ID,
                "Staged app bundle identifier is not allowed."
            );
            identifier = Some(id.to_string());
        } else if let Some(rest) = trimmed.strip_prefix("TeamIdentifier=") {
            ensure!(!saw_team_line, "Ambiguous code signature TeamIdentifier.");
            saw_team_line = true;
            let team = rest.trim();
            if !team.is_empty() && team != "not set" {
                team_identifier = Some(validate_apple_team_id(team)?);
            }
        } else if let Some(rest) = trimmed.strip_prefix("Authority=") {
            let auth = rest.trim();
            if auth.starts_with("Developer ID Application:") {
                developer_id_authorities.push(auth.to_string());
            }
        }
    }
    let identifier = identifier.context("Code signature did not include a bundle identifier.")?;
    Ok(CodesignMetadata {
        identifier,
        team_identifier,
        developer_id_authorities,
        is_adhoc,
    })
}

pub fn enforce_codesign_team(meta: &CodesignMetadata, expected_team: &str) -> Result<()> {
    let expected = validate_apple_team_id(expected_team)?;
    ensure!(
        meta.identifier == EXPECTED_BUNDLE_ID,
        "Staged app bundle identifier is not allowed."
    );
    ensure!(
        !meta.is_adhoc,
        "Refusing to install an ad-hoc signed macOS application bundle."
    );
    ensure!(
        !meta.developer_id_authorities.is_empty(),
        "Staged app is not signed with a Developer ID Application certificate."
    );
    ensure!(
        meta.team_identifier.as_deref() == Some(expected.as_str()),
        "Staged app Apple Developer Team Identifier did not match."
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn compiled_apple_team_id() -> Result<Option<String>> {
    if let Some(raw) = option_env!("TROGDOR_APPLE_TEAM_ID") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Ok(Some(validate_apple_team_id(trimmed)?));
        }
    }
    Ok(None)
}

#[cfg(target_os = "macos")]
async fn extract_verified_app_team_id(app: &Path) -> Result<String> {
    assert_app_layout(app)?;
    run_codesign(&["--verify", "--deep", "--strict"], app).await?;
    let output = run_codesign(&["-d", "--verbose=2"], app).await?;
    let meta = parse_codesign_metadata(&String::from_utf8_lossy(&output.stderr))?;
    ensure!(
        !meta.is_adhoc && !meta.developer_id_authorities.is_empty(),
        "Installed app is not signed with an Apple Developer ID certificate."
    );
    let team = meta
        .team_identifier
        .as_deref()
        .context("Installed app does not carry an Apple Developer Team Identifier.")?
        .to_string();
    let req = designated_requirement_for_team(&team)?;
    run_codesign(&["--verify", "--deep", "--strict", "-R", &req], app).await?;
    Ok(team)
}

#[cfg(target_os = "macos")]
async fn resolve_expected_team_id(dest_app: Option<&Path>) -> Result<String> {
    if let Some(compiled) = compiled_apple_team_id()? {
        return Ok(compiled);
    }
    if let Some(dest) = dest_app
        && fs::symlink_metadata(dest).is_ok()
    {
        return extract_verified_app_team_id(dest).await;
    }
    bail!(
        "Cannot verify macOS update code signature without a pinned Apple Developer Team Identifier."
    )
}

#[cfg(target_os = "macos")]
pub async fn verify_codesign_for_team(app: &Path, expected_team: &str) -> Result<()> {
    assert_app_layout(app)?;
    let req = designated_requirement_for_team(expected_team)?;
    run_codesign(&["--verify", "--deep", "--strict", "-R", &req], app).await?;
    let output = run_codesign(&["-d", "--verbose=2"], app).await?;
    let meta = parse_codesign_metadata(&String::from_utf8_lossy(&output.stderr))?;
    enforce_codesign_team(&meta, expected_team)
}

#[cfg(target_os = "macos")]
pub async fn verify_codesign(app: &Path, dest_app: Option<&Path>) -> Result<()> {
    let expected_team = resolve_expected_team_id(dest_app).await?;
    verify_codesign_for_team(app, &expected_team).await
}

#[cfg(all(test, target_os = "macos"))]
async fn verify_codesign_allow_adhoc_for_test(app: &Path) -> Result<()> {
    assert_app_layout(app)?;
    run_codesign(&["--verify", "--deep", "--strict"], app).await?;
    let output = run_codesign(&["-d", "--verbose=2"], app).await?;
    let meta = parse_codesign_metadata(&String::from_utf8_lossy(&output.stderr))?;
    ensure!(
        meta.identifier == EXPECTED_BUNDLE_ID,
        "Staged app bundle identifier is not allowed."
    );
    Ok(())
}

#[cfg(target_os = "macos")]
async fn install_into(archive: &Path, dest_app: &Path) -> Result<()> {
    let parent = archive
        .parent()
        .context("Could not stage the update.")?
        .to_path_buf();
    let extract_dir = parent.join("extract");
    create_private_dir(&extract_dir)?;
    let staged_app = extract_release_app(archive, &extract_dir)?;
    verify_codesign(&staged_app, Some(dest_app)).await?;
    let mut swap = begin_swap(&staged_app, dest_app)?;
    if let Err(err) = refresh_managed_cli_symlink(dest_app) {
        drop(swap);
        return Err(err);
    }
    swap.commit();
    Ok(())
}

#[cfg(target_os = "macos")]
fn assert_app_layout(app: &Path) -> Result<()> {
    ensure!(
        app.file_name() == Some(std::ffi::OsStr::new("Trogdor.app")),
        "Staged app layout is invalid."
    );
    let plist = app.join("Contents/Info.plist");
    let macos = app.join("Contents/MacOS");
    let plist_meta = fs::symlink_metadata(&plist).context("Staged app layout is invalid.")?;
    ensure!(
        plist_meta.is_file() && !profiles::is_link(&plist_meta),
        "Staged app layout is invalid."
    );
    let macos_meta = fs::symlink_metadata(&macos).context("Staged app layout is invalid.")?;
    ensure!(
        macos_meta.is_dir() && !profiles::is_link(&macos_meta),
        "Staged app layout is invalid."
    );
    let bytes = read_limited_file(&plist, 64 * 1024)?;
    let expected = EXPECTED_BUNDLE_ID.as_bytes();
    let render = b"dev.trogdor.render";
    ensure!(
        bytes
            .windows(expected.len())
            .any(|window| window == expected),
        "Staged app layout is invalid."
    );
    ensure!(
        !bytes.windows(render.len()).any(|window| window == render),
        "Staged app layout is invalid."
    );
    Ok(())
}

#[cfg(target_os = "macos")]
async fn run_codesign(args: &[&str], app: &Path) -> Result<std::process::Output> {
    ensure!(app.is_absolute(), "Staged app path is not absolute.");
    let mut cmd = tokio::process::Command::new("/usr/bin/codesign");
    cmd.kill_on_drop(true);
    cmd.env_clear();
    cmd.env("PATH", "/usr/bin:/bin");
    cmd.args(args);
    cmd.arg(app);
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    let child = cmd
        .spawn()
        .context("Code signature check could not start.")?;
    let output = tokio::time::timeout(CODESIGN_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| anyhow::anyhow!("Code signature check timed out."))?
        .context("Code signature check failed.")?;
    ensure!(
        output.status.success(),
        "Staged app failed code signature verification."
    );
    ensure!(
        output.stdout.len() <= 64 * 1024 && output.stderr.len() <= 64 * 1024,
        "Code signature check returned too much output."
    );
    Ok(output)
}

#[cfg(target_os = "macos")]
fn refresh_managed_cli_symlink(app: &Path) -> Result<()> {
    let Some(home) = crate::shim::os_home_dir() else {
        return Ok(());
    };
    let bin_dir = home.join(".local/bin");
    if fs::symlink_metadata(&bin_dir).is_err() {
        return Ok(());
    }
    profiles::reject_symlink_ancestors(&bin_dir, "Managed CLI directory")?;
    let link = bin_dir.join("trogdor");
    let meta = match fs::symlink_metadata(&link) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(err).context("Could not inspect the managed CLI symlink.");
        }
    };
    if !profiles::is_link(&meta) {
        return Ok(());
    }
    let target = fs::read_link(&link).context("Could not read the managed CLI symlink.")?;
    if !managed_cli_target(&target) {
        return Ok(());
    }
    let new_cli = app.join("Contents/MacOS/trogdor");
    let cli_meta = fs::symlink_metadata(&new_cli).context("Bundled CLI is missing.")?;
    ensure!(
        cli_meta.is_file() && !profiles::is_link(&cli_meta),
        "Bundled CLI is missing."
    );
    let tmp = bin_dir.join(format!(".trogdor.link.{}", std::process::id()));
    if let Ok(tmp_meta) = fs::symlink_metadata(&tmp) {
        ensure!(
            profiles::is_link(&tmp_meta) || tmp_meta.is_file(),
            "Could not refresh the managed CLI symlink."
        );
        fs::remove_file(&tmp).context("Could not refresh the managed CLI symlink.")?;
    }
    std::os::unix::fs::symlink(&new_cli, &tmp)
        .context("Could not refresh the managed CLI symlink.")?;
    if let Err(err) = fs::rename(&tmp, &link) {
        let _ = fs::remove_file(&tmp);
        return Err(err).context("Could not refresh the managed CLI symlink.");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn managed_cli_target(target: &Path) -> bool {
    let comps: Vec<_> = target.components().collect();
    comps.windows(4).any(|window| {
        matches!(
            (window[0], window[1], window[2], window[3]),
            (
                Component::Normal(app),
                Component::Normal(contents),
                Component::Normal(macos),
                Component::Normal(bin),
            ) if app == "Trogdor.app"
                && contents == "Contents"
                && macos == "MacOS"
                && bin == "trogdor"
        )
    })
}

#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
struct DirSwap {
    dest: PathBuf,
    stage: PathBuf,
    backup: Option<PathBuf>,
    committed: bool,
}

#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
fn begin_swap(stage: &Path, dest: &Path) -> Result<DirSwap> {
    ensure!(
        stage.is_absolute() && dest.is_absolute(),
        "Could not install the update."
    );
    profiles::reject_symlink_ancestors(stage, "Staged app")?;
    profiles::reject_symlink_ancestors(dest, "Installed app")?;
    let stage_meta = fs::symlink_metadata(stage).context("Could not install the update.")?;
    ensure!(
        stage_meta.is_dir() && !profiles::is_link(&stage_meta),
        "Staged app is not a real directory."
    );
    let backup = if let Ok(dest_meta) = fs::symlink_metadata(dest) {
        ensure!(
            !profiles::is_link(&dest_meta),
            "Refusing to overwrite a symbolic link."
        );
        ensure!(dest_meta.is_dir(), "Refusing to overwrite a non-directory.");
        let parent = dest.parent().context("Could not install the update.")?;
        let name = dest.file_name().context("Could not install the update.")?;
        let backup = parent.join(format!(
            ".{}.old.{}",
            name.to_string_lossy(),
            std::process::id()
        ));
        if let Ok(meta) = fs::symlink_metadata(&backup) {
            ensure!(
                !profiles::is_link(&meta) && meta.is_dir(),
                "Unexpected backup path."
            );
            fs::remove_dir_all(&backup).context("Could not install the update.")?;
        }
        fs::rename(dest, &backup)?;
        Some(backup)
    } else {
        None
    };
    if let Err(err) = fs::rename(stage, dest) {
        if let Some(backup) = &backup {
            let _ = fs::rename(backup, dest);
        }
        return Err(err.into());
    }
    Ok(DirSwap {
        dest: dest.to_path_buf(),
        stage: stage.to_path_buf(),
        backup,
        committed: false,
    })
}

impl DirSwap {
    #[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
    fn commit(&mut self) {
        if let Some(backup) = &self.backup {
            let _ = remove_tree(backup);
        }
        self.committed = true;
    }
}

impl Drop for DirSwap {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if fs::symlink_metadata(&self.dest).is_ok() && fs::symlink_metadata(&self.stage).is_err() {
            let _ = fs::rename(&self.dest, &self.stage);
        }
        if let Some(backup) = &self.backup
            && fs::symlink_metadata(&self.dest).is_err()
        {
            let _ = fs::rename(backup, &self.dest);
        }
    }
}

pub fn extract_release_app(archive: &Path, dest_dir: &Path) -> Result<PathBuf> {
    profiles::reject_symlink_ancestors(dest_dir, "Update staging directory")?;
    let dest_meta = fs::symlink_metadata(dest_dir).context("Could not stage the update.")?;
    ensure!(
        dest_meta.is_dir() && !profiles::is_link(&dest_meta),
        "Update staging directory is not a real directory."
    );
    ensure!(
        fs::read_dir(dest_dir)
            .context("Could not stage the update.")?
            .next()
            .is_none(),
        "Update staging directory is not empty."
    );
    let file = open_private_file(archive)?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut tar_archive = tar::Archive::new(decoder);
    tar_archive.set_preserve_permissions(false);
    tar_archive.set_preserve_ownerships(false);
    tar_archive.set_preserve_mtime(false);
    tar_archive.set_unpack_xattrs(false);
    let entries = tar_archive
        .entries()
        .context("Release archive is not a valid tar.gz.")?;
    let mut count = 0usize;
    let mut uncompressed = 0u64;
    let mut seen = std::collections::HashSet::new();
    for entry in entries {
        let mut entry = entry.context("Release archive is not a valid tar.gz.")?;
        count += 1;
        ensure!(
            count <= MAX_TAR_ENTRIES,
            "Release archive has too many entries."
        );
        // Reject archive separators before Windows Path::components can normalize them.
        // Use the effective entry bytes so GNU/PAX long names receive the same check.
        ensure!(
            !entry.path_bytes().contains(&b'\\'),
            "Release archive contains an unsafe path."
        );
        let raw = entry
            .path()
            .context("Release archive contains an unsafe path.")?;
        let rel = validate_tar_rel(&raw)?;
        ensure!(
            seen.insert(rel.clone()),
            "Release archive contains a duplicate path."
        );
        if entry
            .link_name_bytes()
            .is_some_and(|bytes| !bytes.is_empty())
        {
            bail!("Release archive contains a symbolic link.");
        }
        match entry.header().entry_type() {
            tar::EntryType::Directory => {
                ensure_extracted_dir(dest_dir, &rel)?;
            }
            tar::EntryType::Regular => {
                let size = entry
                    .header()
                    .size()
                    .context("Release archive entry is invalid.")?;
                ensure!(
                    size <= MAX_ENTRY_BYTES,
                    "Release archive entry is too large."
                );
                uncompressed = uncompressed.saturating_add(size);
                ensure!(
                    uncompressed <= MAX_UNCOMPRESSED_BYTES,
                    "Release archive is too large."
                );
                ensure_extracted_parents(dest_dir, &rel)?;
                let path = join_under(dest_dir, &rel)?;
                let mode = safe_file_mode(entry.header().mode().unwrap_or(0o644));
                let mut out = create_private_file(&path, mode)?;
                let written = std::io::copy(&mut (&mut entry).take(size + 1), &mut out)
                    .context("Release archive entry is invalid.")?;
                ensure!(
                    written == size,
                    "Release archive entry length did not match."
                );
                out.sync_all().context("Could not stage the update.")?;
            }
            tar::EntryType::Symlink | tar::EntryType::Link => {
                bail!("Release archive contains a symbolic link.");
            }
            _ => bail!("Release archive contains an unsupported entry."),
        }
    }
    let app = dest_dir.join("Trogdor.app");
    let meta =
        fs::symlink_metadata(&app).context("Release archive did not contain Trogdor.app.")?;
    ensure!(
        meta.is_dir() && !profiles::is_link(&meta),
        "Release archive did not contain Trogdor.app."
    );
    Ok(app)
}

fn validate_tar_rel(path: &Path) -> Result<PathBuf> {
    ensure!(
        !path.as_os_str().is_empty(),
        "Release archive contains an unsafe path."
    );
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => {
                let Some(text) = part.to_str() else {
                    bail!("Release archive contains an unsafe path.");
                };
                ensure!(
                    safe_tar_component(text),
                    "Release archive contains an unsafe path."
                );
                clean.push(text);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("Release archive contains an unsafe path.");
            }
        }
    }
    ensure!(
        !clean.as_os_str().is_empty() && clean.components().count() <= 16,
        "Release archive contains an unsafe path."
    );
    ensure!(
        clean.components().next() == Some(Component::Normal(std::ffi::OsStr::new("Trogdor.app"))),
        "Release archive must contain only Trogdor.app."
    );
    for component in clean.components() {
        if let Component::Normal(part) = component {
            let text = part.to_string_lossy();
            if text.ends_with(".app") && text != "Trogdor.app" {
                bail!("Release archive contains an unexpected app bundle.");
            }
        }
    }
    ensure!(
        clean.to_string_lossy().len() <= 512,
        "Release archive contains an unsafe path."
    );
    Ok(clean)
}

fn safe_tar_component(text: &str) -> bool {
    let bytes = text.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 255
        && bytes
            .iter()
            .all(|b| (0x20..=0x7e).contains(b) && *b != b'\\' && *b != b':')
        && text != "."
        && text != ".."
}

fn join_under(root: &Path, rel: &Path) -> Result<PathBuf> {
    let mut acc = root.to_path_buf();
    for component in rel.components() {
        match component {
            Component::Normal(part) => acc.push(part),
            _ => bail!("Release archive contains an unsafe path."),
        }
    }
    ensure!(
        acc.starts_with(root),
        "Release archive contains an unsafe path."
    );
    Ok(acc)
}

fn ensure_extracted_parents(root: &Path, rel: &Path) -> Result<()> {
    let Some(parent) = rel.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    ensure_extracted_dir(root, parent)?;
    Ok(())
}

fn ensure_extracted_dir(root: &Path, rel: &Path) -> Result<PathBuf> {
    let mut acc = root.to_path_buf();
    for component in rel.components() {
        let Component::Normal(part) = component else {
            bail!("Release archive contains an unsafe path.");
        };
        acc.push(part);
        match fs::symlink_metadata(&acc) {
            Ok(meta) => {
                ensure!(
                    meta.is_dir() && !profiles::is_link(&meta),
                    "Release archive contains an unsafe path."
                );
            }
            Err(_) => {
                fs::create_dir(&acc).context("Could not stage the update.")?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&acc, fs::Permissions::from_mode(0o755))
                        .context("Could not stage the update.")?;
                }
                let meta = fs::symlink_metadata(&acc).context("Could not stage the update.")?;
                ensure!(
                    meta.is_dir() && !profiles::is_link(&meta),
                    "Release archive contains an unsafe path."
                );
            }
        }
    }
    Ok(acc)
}

fn safe_file_mode(mode: u32) -> u32 {
    if mode & 0o111 != 0 { 0o755 } else { 0o644 }
}

fn api_client() -> Result<reqwest::Client> {
    http_client(reqwest::redirect::Policy::none()).context("Could not start the update check.")
}

fn download_client() -> Result<reqwest::Client> {
    http_client(download_redirects()).context("Could not start the update download.")
}

fn http_client(redirects: reqwest::redirect::Policy) -> Result<reqwest::Client, reqwest::Error> {
    crate::credentials::ensure_tls_provider();
    reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(redirects)
        .retry(reqwest::retry::never())
        .timeout(HTTP_TOTAL)
        .connect_timeout(HTTP_TIMEOUT)
        .read_timeout(HTTP_TIMEOUT)
        .min_tls_version(reqwest::tls::Version::TLS_1_2)
        .user_agent(USER_AGENT)
        .build()
}

fn download_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() > 3 {
            return attempt.error("too many redirects");
        }
        match classify_download_url(attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(message) => attempt.error(message),
        }
    })
}

async fn read_response(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    if let Some(len) = response.content_length() {
        ensure!(len <= limit as u64, "Update download is too large.");
    }
    let mut buf = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("Update check failed."))?
    {
        let next = buf.len().saturating_add(chunk.len());
        ensure!(next <= limit, "Update download is too large.");
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

async fn download_to_file(url: &str, dest: &Path, limit: usize) -> Result<()> {
    let parsed = reqwest::Url::parse(url).context("Release asset URL is not allowed.")?;
    classify_download_url(&parsed)
        .map_err(|_| anyhow::anyhow!("Release asset URL is not allowed."))?;
    let client = download_client()?;
    let mut response = client
        .get(parsed)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Update download failed."))?;
    let status = response.status();
    if !status.is_success() {
        bail!("Update download failed (HTTP {}).", status.as_u16());
    }
    classify_download_url(response.url())
        .map_err(|_| anyhow::anyhow!("Update download failed."))?;
    if let Some(len) = response.content_length() {
        ensure!(len <= limit as u64, "Update download is too large.");
    }
    let mut file = create_private_file(dest, 0o600)?;
    let mut total = 0usize;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("Update download failed."))?
    {
        total = total.saturating_add(chunk.len());
        ensure!(total <= limit, "Update download is too large.");
        file.write_all(&chunk)
            .context("Could not stage the update.")?;
    }
    ensure!(total > 0, "Update download was empty.");
    file.sync_all().context("Could not stage the update.")?;
    Ok(())
}

fn create_private_dir(path: &Path) -> Result<()> {
    profiles::reject_symlink_ancestors(path, "Update staging directory")?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(path)
        .context("Could not stage the update.")?;
    let meta = fs::symlink_metadata(path).context("Could not stage the update.")?;
    ensure!(
        meta.is_dir() && !profiles::is_link(&meta),
        "Update staging directory is not a real directory."
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .context("Could not stage the update.")?;
    }
    Ok(())
}

fn create_private_file(path: &Path, mode: u32) -> Result<fs::File> {
    #[cfg(not(unix))]
    let _ = mode;
    if let Some(parent) = path.parent() {
        profiles::reject_symlink_ancestors(parent, "Update staging directory")?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000);
    }
    options.open(path).context("Could not stage the update.")
}

fn open_private_file(path: &Path) -> Result<fs::File> {
    let meta = fs::symlink_metadata(path).context("Could not read the staged update.")?;
    ensure!(
        meta.is_file() && !profiles::is_link(&meta) && meta.len() <= MAX_BUNDLE_BYTES as u64,
        "Staged update is not a regular file."
    );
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
    let file = options
        .open(path)
        .context("Could not read the staged update.")?;
    let opened = file
        .metadata()
        .context("Could not read the staged update.")?;
    ensure!(
        opened.is_file() && !profiles::is_link(&opened),
        "Staged update is not a regular file."
    );
    Ok(file)
}

fn read_limited_file(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = open_private_file(path)?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .context("Could not read the staged update.")?;
    ensure!(bytes.len() <= limit, "Update download is too large.");
    Ok(bytes)
}

/// Newer release used to draw Settings → About without contacting the network.
///
/// Asset URLs are the canonical GitHub release paths for this owner and repo.
/// Capture runs never download them.
pub fn capture_available_fixture() -> UpdateInfo {
    let config = UpdateConfig::builtin();
    let version = fixture_newer_than(config.current());
    let asset_name = platform_asset_name(&version, config.target());
    let tag = format!("v{version}");
    let html_url = format!(
        "https://github.com/{}/{}/releases/tag/{tag}",
        config.owner(),
        config.repo()
    );
    let html_url = validate_release_page_url(&html_url, &config).expect("fixture release page");
    let asset_url = format!(
        "https://github.com/{}/{}/releases/download/{tag}/{asset_name}",
        config.owner(),
        config.repo()
    );
    let sums_url = format!(
        "https://github.com/{}/{}/releases/download/{tag}/{SUMS_NAME}",
        config.owner(),
        config.repo()
    );
    let sums_sig_url = format!(
        "https://github.com/{}/{}/releases/download/{tag}/{SUMS_SIG_NAME}",
        config.owner(),
        config.repo()
    );
    validate_asset_url(&asset_url, &config, &version, &asset_name).expect("fixture asset");
    validate_asset_url(&sums_url, &config, &version, SUMS_NAME).expect("fixture sums");
    validate_asset_url(&sums_sig_url, &config, &version, SUMS_SIG_NAME).expect("fixture sums sig");
    UpdateInfo {
        version,
        tag,
        html_url,
        notes: "Maintenance release.".into(),
        asset: UpdateAsset {
            name: asset_name,
            url: asset_url,
            size: 1024,
        },
        sums: UpdateAsset {
            name: SUMS_NAME.into(),
            url: sums_url,
            size: 128,
        },
        sums_sig: UpdateAsset {
            name: SUMS_SIG_NAME.into(),
            url: sums_sig_url,
            size: 256,
        },
    }
}

fn fixture_newer_than(current: &SemVer) -> SemVer {
    let showcase = SemVer::parse("0.2.0").expect("showcase version");
    if current < &showcase {
        return showcase;
    }
    let bumped = format!(
        "{}.{}.{}",
        current.major,
        current.minor,
        current.patch.saturating_add(1)
    );
    let parsed = SemVer::parse(&bumped).unwrap_or(showcase);
    if &parsed > current {
        parsed
    } else {
        SemVer::parse(&format!("{}.0.0", current.major.saturating_add(1))).expect("major bump")
    }
}

/// Spawn this same executable again. Used only after a verified in-place install.
///
/// Arguments are separate argv entries. Control characters are rejected before
/// any process is created.
pub fn relaunch_current_app(args: &[std::ffi::OsString]) -> Result<()> {
    validate_relaunch_args(args)?;
    let exe = std::env::current_exe().context("Could not relaunch Trogdor.")?;
    profiles::reject_symlink_ancestors(&exe, "Running executable")?;
    let meta = fs::symlink_metadata(&exe).context("Could not relaunch Trogdor.")?;
    ensure!(
        meta.is_file() && !profiles::is_link(&meta),
        "Could not relaunch Trogdor."
    );
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.spawn().context("Could not relaunch Trogdor.")?;
    Ok(())
}

fn validate_relaunch_args(args: &[std::ffi::OsString]) -> Result<()> {
    ensure!(args.len() <= 12, "Could not relaunch Trogdor.");
    for arg in args {
        let Some(text) = arg.to_str() else {
            bail!("Could not relaunch Trogdor.");
        };
        ensure!(
            !text.is_empty() && text.len() <= 4096 && !text.chars().any(|c| c.is_control()),
            "Could not relaunch Trogdor."
        );
    }
    Ok(())
}

fn remove_tree(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if profiles::is_link(&meta) => {
            bail!("Refusing to delete a symbolic link.");
        }
        Ok(meta) if meta.is_dir() => {
            fs::remove_dir_all(path)?;
            Ok(())
        }
        Ok(_) => {
            fs::remove_file(path)?;
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, fs, io::Write};

    #[test]
    fn capture_fixture_is_a_newer_allowlisted_release() {
        let config = UpdateConfig::builtin();
        let info = capture_available_fixture();
        assert!(info.version > *config.current());
        assert_eq!(
            validate_release_page_url(&info.html_url, &config).unwrap(),
            info.html_url
        );
        validate_asset_url(&info.asset.url, &config, &info.version, &info.asset.name).unwrap();
        validate_asset_url(&info.sums.url, &config, &info.version, SUMS_NAME).unwrap();
        assert!(!info.notes.chars().any(|c| c.is_control()));
        assert!(!info.html_url.chars().any(|c| c.is_control()));
    }

    #[test]
    fn relaunch_rejects_control_characters_before_spawning() {
        let err = relaunch_current_app(&[OsString::from("ok\n")]).unwrap_err();
        assert!(err.to_string().contains("Could not relaunch"));
    }

    fn config_at(version: &str, os: &str, arch: &str) -> UpdateConfig {
        UpdateConfig::builtin()
            .with_current(SemVer::parse(version).unwrap())
            .with_target(os, arch)
            .unwrap()
    }

    fn release_json(body: &str, assets: &[(&str, &str, u64)]) -> Vec<u8> {
        let assets: Vec<_> = assets
            .iter()
            .map(|(name, url, size)| {
                serde_json::json!({
                    "name": name,
                    "browser_download_url": url,
                    "size": size,
                })
            })
            .collect();
        serde_json::to_vec(&serde_json::json!({
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/openasocket/Trogdor/releases/tag/v0.2.0",
            "body": body,
            "assets": assets,
        }))
        .unwrap()
    }

    fn macos_asset() -> (&'static str, &'static str, u64) {
        (
            "trogdor-0.2.0-macos-arm64.tar.gz",
            "https://github.com/openasocket/Trogdor/releases/download/v0.2.0/trogdor-0.2.0-macos-arm64.tar.gz",
            1024,
        )
    }

    #[test]
    fn semver_orders_prerelease_below_release_and_rejects_garbage() {
        let rc = SemVer::parse("v0.2.0-rc.1").unwrap();
        let stable = SemVer::parse("0.2.0").unwrap();
        assert!(rc < stable);
        assert_eq!(
            SemVer::parse("V1.2.3").unwrap(),
            SemVer::parse("1.2.3").unwrap()
        );
        assert!(SemVer::parse("1.0.0-1").unwrap() < SemVer::parse("1.0.0-alpha").unwrap());
        assert!(SemVer::parse("1.0.0-alpha").unwrap() < SemVer::parse("1.0.0-alpha.1").unwrap());
        assert!(
            SemVer::parse("1.0.0-alpha.1").unwrap() < SemVer::parse("1.0.0-alpha.beta").unwrap()
        );
        assert!(SemVer::parse("1.2.3+build.7").unwrap() == SemVer::parse("1.2.3").unwrap());
        for bad in [
            "",
            "v",
            "1.2",
            "01.2.3",
            "1.2.3-",
            "1.2.3-rc..1",
            "1.2.3.4",
            "1.2.3 ",
            "1.2.3\n",
            "1.2.3-01",
        ] {
            assert!(SemVer::parse(bad).is_err(), "{bad}");
        }
        assert!(SemVer::parse(&"1".repeat(10_000)).is_err());
    }

    #[test]
    fn builtin_config_is_the_official_github_repo() {
        assert!(parse_allowed_repository("http://github.com/openasocket/Trogdor").is_none());
        assert!(parse_allowed_repository("https://evil.example/openasocket/Trogdor").is_none());
        assert!(parse_allowed_repository("https://github.com/openasocket/Trogdor/extra").is_none());
        assert_eq!(
            parse_allowed_repository("https://github.com/openasocket/Trogdor.git").unwrap(),
            ("openasocket".into(), "Trogdor".into())
        );
        let config = UpdateConfig::builtin();
        assert_eq!(config.owner(), "openasocket");
        assert_eq!(config.repo(), "Trogdor");
        assert_eq!(
            config.current(),
            &SemVer::parse(env!("CARGO_PKG_VERSION")).unwrap()
        );
        let url = releases_latest_url(&config).unwrap();
        assert_eq!(
            url.as_str(),
            "https://api.github.com/repos/openasocket/Trogdor/releases/latest"
        );
    }

    #[test]
    fn release_http_states_distinguish_no_release_rate_limits_and_failures() {
        let mut headers = reqwest::header::HeaderMap::new();
        assert_eq!(
            release_http_state(404, &headers).unwrap(),
            Some(UpdateCheckState::NoPublishedRelease)
        );
        assert!(release_http_state(200, &headers).unwrap().is_none());
        for status in [301, 401, 403, 500, 503] {
            assert!(release_http_state(status, &headers).is_err());
        }
        assert!(
            release_http_state(429, &headers)
                .unwrap_err()
                .to_string()
                .contains("temporarily limited")
        );
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        assert!(
            release_http_state(403, &headers)
                .unwrap_err()
                .to_string()
                .contains("temporarily limited")
        );
    }

    #[test]
    fn release_parser_selects_platform_asset_and_rejects_hostile_urls() {
        let notes = "hello \u{1b}[31mred\u{1b}[0m\nnext";
        let bytes = release_json(
            notes,
            &[
                macos_asset(),
                (
                    "trogdor-0.2.0-linux-x86_64.tar.gz",
                    "https://github.com/openasocket/Trogdor/releases/download/v0.2.0/trogdor-0.2.0-linux-x86_64.tar.gz",
                    2048,
                ),
                (
                    "trogdor-0.2.0-windows-x86_64.tar.gz",
                    "https://github.com/openasocket/Trogdor/releases/download/v0.2.0/trogdor-0.2.0-windows-x86_64.tar.gz",
                    4096,
                ),
                (
                    "SHA256SUMS",
                    "https://github.com/openasocket/Trogdor/releases/download/v0.2.0/SHA256SUMS",
                    128,
                ),
                (
                    "SHA256SUMS.sig",
                    "https://github.com/openasocket/Trogdor/releases/download/v0.2.0/SHA256SUMS.sig",
                    256,
                ),
            ],
        );
        let macos = parse_latest_release(&bytes, &config_at("0.1.0", "macos", "arm64")).unwrap();
        let info = macos.update().unwrap();
        assert_eq!(info.asset.name, "trogdor-0.2.0-macos-arm64.tar.gz");
        assert_eq!(info.notes, "hello red\nnext");
        assert!(
            info.html_url
                .starts_with("https://github.com/openasocket/Trogdor/")
        );
        let linux = parse_latest_release(&bytes, &config_at("0.1.0", "linux", "x86_64")).unwrap();
        assert_eq!(
            linux.update().unwrap().asset.name,
            "trogdor-0.2.0-linux-x86_64.tar.gz"
        );
        let windows =
            parse_latest_release(&bytes, &config_at("0.1.0", "windows", "x86_64")).unwrap();
        assert_eq!(
            windows.update().unwrap().asset.name,
            "trogdor-0.2.0-windows-x86_64.tar.gz"
        );
        assert!(matches!(
            parse_latest_release(&bytes, &config_at("0.2.0", "macos", "arm64")).unwrap(),
            UpdateCheckState::UpToDate
        ));
        assert!(
            parse_latest_release(&bytes, &config_at("9.0.0", "macos", "arm64")).unwrap()
                == UpdateCheckState::UpToDate
        );

        let mut hostile = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap();
        hostile["html_url"] =
            serde_json::json!("http://github.com/openasocket/Trogdor/releases/tag/v0.2.0");
        assert!(
            parse_latest_release(
                &serde_json::to_vec(&hostile).unwrap(),
                &config_at("0.1.0", "macos", "arm64")
            )
            .is_err()
        );
        hostile["html_url"] =
            serde_json::json!("https://github.com.evil/openasocket/Trogdor/releases/tag/v0.2.0");
        assert!(
            parse_latest_release(
                &serde_json::to_vec(&hostile).unwrap(),
                &config_at("0.1.0", "macos", "arm64")
            )
            .is_err()
        );
        hostile["html_url"] = serde_json::json!("https://evil.example/releases/tag/v0.2.0");
        assert!(
            parse_latest_release(
                &serde_json::to_vec(&hostile).unwrap(),
                &config_at("0.1.0", "macos", "arm64")
            )
            .is_err()
        );
        hostile["html_url"] =
            serde_json::json!("https://github.com/openasocket/Trogdor/releases/tag/v0.2.0\n");
        assert!(
            parse_latest_release(
                &serde_json::to_vec(&hostile).unwrap(),
                &config_at("0.1.0", "macos", "arm64")
            )
            .is_err()
        );
        hostile["html_url"] =
            serde_json::json!("https://github.com/attacker/Trogdor/releases/tag/v0.2.0");
        assert!(
            parse_latest_release(
                &serde_json::to_vec(&hostile).unwrap(),
                &config_at("0.1.0", "macos", "arm64")
            )
            .is_err()
        );

        let bytes = release_json("notes \u{1b}]0;pwn\u{7}ok", &[macos_asset()]);
        let err = parse_latest_release(&bytes, &config_at("0.1.0", "macos", "arm64")).unwrap_err();
        assert!(err.to_string().contains("checksum") || err.to_string().contains("archive"));
        assert_eq!(
            sanitize_release_notes("notes \u{1b}]0;pwn\u{7}ok"),
            "notes ok"
        );
    }

    #[test]
    fn download_urls_reject_cleartext_and_foreign_hosts() {
        let config = config_at("0.1.0", "macos", "arm64");
        let version = SemVer::parse("0.2.0").unwrap();
        let name = "trogdor-0.2.0-macos-arm64.tar.gz";
        assert!(
            validate_asset_url(
                "https://github.com/openasocket/Trogdor/releases/download/v0.2.0/trogdor-0.2.0-macos-arm64.tar.gz",
                &config,
                &version,
                name,
            )
            .is_ok()
        );
        for raw in [
            "http://github.com/openasocket/Trogdor/releases/download/v0.2.0/trogdor-0.2.0-macos-arm64.tar.gz",
            "https://evil.example/trogdor-0.2.0-macos-arm64.tar.gz",
            "https://objects.githubusercontent.com.evil/trogdor-0.2.0-macos-arm64.tar.gz",
            "file:///tmp/trogdor-0.2.0-macos-arm64.tar.gz",
            "https://github.com/openasocket/Trogdor/releases/download/v0.2.0/../trogdor-0.2.0-macos-arm64.tar.gz",
            "https://user:pass@github.com/openasocket/Trogdor/releases/download/v0.2.0/trogdor-0.2.0-macos-arm64.tar.gz",
        ] {
            assert!(
                validate_asset_url(raw, &config, &version, name).is_err(),
                "{raw}"
            );
        }
        let cdn =
            reqwest::Url::parse("https://release-assets.githubusercontent.com/asset?token=abc")
                .unwrap();
        assert!(classify_download_url(&cdn).is_ok());
        let bad = reqwest::Url::parse("https://example.com/asset").unwrap();
        assert!(classify_download_url(&bad).is_err());
    }

    #[test]
    fn sha256sums_accepts_a_matching_file_and_rejects_a_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trogdor-0.2.0-macos-arm64.tar.gz");
        fs::write(&path, b"archive-bytes").unwrap();
        let digest = ring::digest::digest(&ring::digest::SHA256, b"archive-bytes");
        let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let sums =
            Sha256Sums::parse(&format!("{hex}  trogdor-0.2.0-macos-arm64.tar.gz\n")).unwrap();
        sums.verify_file("trogdor-0.2.0-macos-arm64.tar.gz", &path)
            .unwrap();
        let bad = Sha256Sums::parse(&format!(
            "{}  trogdor-0.2.0-macos-arm64.tar.gz\n",
            "ab".repeat(32)
        ))
        .unwrap();
        assert!(
            bad.verify_file("trogdor-0.2.0-macos-arm64.tar.gz", &path)
                .unwrap_err()
                .to_string()
                .contains("checksum")
        );
        assert!(Sha256Sums::parse("../evil  aa\n").is_err());
        assert!(Sha256Sums::parse(&format!("zzzz{}  SHA256SUMS\n", "aa")).is_err());
    }

    fn gzip_tar(headers_and_bodies: &[([u8; 512], &[u8])]) -> Vec<u8> {
        let mut raw = Vec::new();
        for (header, body) in headers_and_bodies {
            raw.extend_from_slice(header);
            raw.extend_from_slice(body);
            let pad = (512 - (body.len() % 512)) % 512;
            raw.extend(std::iter::repeat_n(0, pad));
        }
        raw.extend(std::iter::repeat_n(0u8, 1024));
        let mut out = Vec::new();
        let mut enc = flate2::write::GzEncoder::new(&mut out, flate2::Compression::default());
        enc.write_all(&raw).unwrap();
        enc.finish().unwrap();
        out
    }

    fn ustar(name: &str, typeflag: u8, link: &str, size: u64) -> [u8; 512] {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        let mode = format!("{:07o}\0", 0o644);
        header[100..108].copy_from_slice(mode.as_bytes());
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size_field = format!("{size:011o}\0");
        header[124..136].copy_from_slice(size_field.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].fill(b' ');
        header[156] = typeflag;
        header[157..157 + link.len()].copy_from_slice(link.as_bytes());
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
        let sum_field = format!("{sum:06o}\0 ");
        header[148..156].copy_from_slice(sum_field.as_bytes());
        header
    }

    #[test]
    fn extract_rejects_traversal_absolute_paths_and_symlinks() {
        let good = gzip_tar(&[
            (ustar("Trogdor.app", b'5', "", 0), b""),
            (ustar("Trogdor.app/Contents", b'5', "", 0), b""),
            (ustar("Trogdor.app/Contents/Info.plist", b'0', "", 2), b"ok"),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("good.tar.gz");
        fs::write(&archive, good).unwrap();
        let dest = dir.path().join("extract");
        fs::create_dir(&dest).unwrap();
        let app = extract_release_app(&archive, &dest).unwrap();
        assert_eq!(fs::read(app.join("Contents/Info.plist")).unwrap(), b"ok");

        for (name, flag, link, body) in [
            ("../evil", b'0', "", &b"pwn"[..]),
            ("/tmp/evil", b'0', "", &b"pwn"[..]),
            ("Trogdor.app/../../evil", b'0', "", &b"pwn"[..]),
            ("Trogdor.app/Contents/MacOS/link", b'2', "/tmp/evil", b""),
        ] {
            let packed = gzip_tar(&[(ustar(name, flag, link, body.len() as u64), body)]);
            let root = tempfile::tempdir().unwrap();
            let archive = root.path().join("bad.tar.gz");
            fs::write(&archive, packed).unwrap();
            let dest = root.path().join("extract");
            fs::create_dir(&dest).unwrap();
            assert!(extract_release_app(&archive, &dest).is_err(), "{name}");
            assert!(!root.path().join("evil").exists());
            assert!(!dest.join("evil").exists());
        }
    }

    #[test]
    fn atomic_replace_swaps_and_rolls_back_without_following_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("Trogdor.app");
        let stage = dir.path().join("stage.app");
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("old"), b"old").unwrap();
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("new"), b"new").unwrap();
        {
            let swap = begin_swap(&stage, &dest).unwrap();
            assert_eq!(fs::read(dest.join("new")).unwrap(), b"new");
            drop(swap);
        }
        assert_eq!(fs::read(dest.join("old")).unwrap(), b"old");
        assert!(!dest.join("new").exists());
        assert_eq!(fs::read(stage.join("new")).unwrap(), b"new");

        let mut swap = begin_swap(&stage, &dest).unwrap();
        swap.commit();
        assert_eq!(fs::read(dest.join("new")).unwrap(), b"new");

        #[cfg(unix)]
        {
            let link = dir.path().join("linked.app");
            std::os::unix::fs::symlink(&dest, &link).unwrap();
            let another = dir.path().join("another.app");
            fs::create_dir(&another).unwrap();
            assert!(begin_swap(&another, &link).is_err());
            assert!(profiles::is_link(&fs::symlink_metadata(&link).unwrap()));
        }
    }

    #[tokio::test]
    async fn api_client_rejects_cleartext() {
        let client = api_client().unwrap();
        assert!(client.get("http://127.0.0.1:9/").send().await.is_err());
    }

    #[tokio::test]
    async fn manual_publish_leaves_user_state_untouched() {
        assert!(in_place_install_target().is_none());
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let db = data.join("state.sqlite3");
        let defaults = data.join("active-defaults.json");
        fs::write(&db, b"db-bytes").unwrap();
        fs::write(&defaults, b"defaults").unwrap();
        let payload = b"verified-bytes";
        let digest = ring::digest::digest(&ring::digest::SHA256, payload);
        let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let name = "trogdor-0.2.0-macos-arm64.tar.gz";
        let sums = format!("{hex}  {name}\n");
        use base64::Engine as _;
        use ring::signature::KeyPair as _;
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let mut pubkey = [0u8; 32];
        pubkey.copy_from_slice(kp.public_key().as_ref());
        let keys = vec![ReleaseVerifyingKey::new("test-key-1", pubkey).unwrap()];
        let sig = kp.sign(sums.as_bytes());
        let sig_env = serde_json::json!({
            "v": 1,
            "alg": "Ed25519",
            "kid": "test-key-1",
            "sig": base64::engine::general_purpose::STANDARD.encode(sig.as_ref()),
        })
        .to_string();
        let config = config_at("0.1.0", "macos", "arm64");
        let info = UpdateInfo {
            version: SemVer::parse("0.2.0").unwrap(),
            tag: "v0.2.0".into(),
            html_url: "https://github.com/openasocket/Trogdor/releases/tag/v0.2.0".into(),
            notes: "notes".into(),
            asset: UpdateAsset {
                name: name.into(),
                url: format!(
                    "https://github.com/openasocket/Trogdor/releases/download/v0.2.0/{name}"
                ),
                size: payload.len() as u64,
            },
            sums: UpdateAsset {
                name: SUMS_NAME.into(),
                url: "https://github.com/openasocket/Trogdor/releases/download/v0.2.0/SHA256SUMS"
                    .into(),
                size: sums.len() as u64,
            },
            sums_sig: UpdateAsset {
                name: SUMS_SIG_NAME.into(),
                url:
                    "https://github.com/openasocket/Trogdor/releases/download/v0.2.0/SHA256SUMS.sig"
                        .into(),
                size: sig_env.len() as u64,
            },
        };
        let stage = prepare_stage(&data).unwrap();
        fs::write(stage.path.join(SUMS_NAME), &sums).unwrap();
        fs::write(stage.path.join(SUMS_SIG_NAME), &sig_env).unwrap();
        fs::write(stage.path.join(name), payload).unwrap();
        verify_staged_manifest_with_keys(
            &stage.path.join(SUMS_NAME),
            &stage.path.join(SUMS_SIG_NAME),
            &stage.path.join(name),
            name,
            &keys,
        )
        .unwrap();
        let published = publish_verified(&stage.path.join(name), &stage.updates, name).unwrap();
        assert_eq!(fs::read(&published).unwrap(), payload);
        assert_eq!(fs::read(&db).unwrap(), b"db-bytes");
        assert_eq!(fs::read(&defaults).unwrap(), b"defaults");
        assert!(info.version > *config.current());
        validate_asset_url(&info.asset.url, &config, &info.version, name).unwrap();
        validate_release_page_url(&info.html_url, &config).unwrap();
        assert!(published.starts_with(data.join("updates")));
        assert_ne!(published, db);
        assert_ne!(published, defaults);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn production_verify_codesign_rejects_adhoc_bundle_while_test_helper_accepts() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().canonicalize().unwrap().join("Trogdor.app");
        let macos = app.join("Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{EXPECTED_BUNDLE_ID}</string>
<key>CFBundleExecutable</key><string>trogdor-desktop</string>
<key>CFBundleName</key><string>Trogdor</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>"#
            ),
        )
        .unwrap();
        // Copy /usr/bin/true so codesign signs a valid Mach-O executable inside the temp fixture.
        fs::copy("/usr/bin/true", macos.join("trogdor-desktop")).unwrap();
        let status = std::process::Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-", "--identifier", EXPECTED_BUNDLE_ID])
            .arg(&app)
            .status()
            .unwrap();
        assert!(status.success());

        verify_codesign_allow_adhoc_for_test(&app).await.unwrap();
        assert!(verify_codesign(&app, None).await.is_err());
        assert!(verify_codesign(&app, Some(&app)).await.is_err());
        assert!(verify_codesign_for_team(&app, "ABCDE12345").await.is_err());
    }
}
