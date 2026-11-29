//! Self-update from the latest published GitHub release with Ed25519 verification.
//!
//! `releases/latest` only ever returns a published, non-prerelease release.
//! CI creates every release as a draft, so unreviewed builds are never offered here.

use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use reqwest::blocking::Client;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const LATEST_RELEASE: &str =
    "https://api.github.com/repos/krakerz/How-Much-Token-Left/releases/latest";
const PINNED_DOWNLOAD_PREFIX: &str =
    "https://github.com/krakerz/How-Much-Token-Left/releases/download/";
const UPDATE_URL_ENV: &str = "HMTL_UPDATE_URL";
const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// Ed25519 public key (32 raw bytes, base64-encoded) matching `RELEASE_SIGNING_KEY`.
const RELEASE_PUBLIC_KEY_B64: &str = "C3AE6lwuKrH1MyDKnKkZKm8P++Xf3AVy7MacO/UY57g=";

/// Connect timeout for update HTTP requests.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Request timeout for release metadata and `.sig` downloads.
const METADATA_TIMEOUT: Duration = Duration::from_secs(30);
/// Request timeout for release asset downloads.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// Maximum accepted `.sig` payload size (4 KiB; Ed25519 signatures are 64 bytes).
const MAX_SIG_BYTES: usize = 4 * 1024;
/// Expected Ed25519 signature length in bytes.
const ED25519_SIG_LEN: usize = 64;
/// Maximum accepted release asset size (100 MiB).
const MAX_ASSET_BYTES: u64 = 100 * 1024 * 1024;

/// How this copy was installed, which decides what an update replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallKind {
    /// `install.sh` from the release archive: the binary in `~/.local/bin/hmtl`.
    #[cfg_attr(
        all(target_os = "windows", not(test)),
        expect(dead_code, reason = "constructed on Unix")
    )]
    Archive,
    /// An AppImage file.
    #[cfg_attr(
        all(target_os = "windows", not(test)),
        expect(dead_code, reason = "constructed on Unix")
    )]
    AppImage(PathBuf),
    /// A portable Windows zip install (`hmtl.exe`).
    #[cfg_attr(
        all(not(target_os = "windows"), not(test)),
        expect(dead_code, reason = "constructed on Windows")
    )]
    WindowsZip(PathBuf),
    /// Running from a build tree or another install method; updating does not apply.
    Source,
}

impl InstallKind {
    /// Human-readable description of the installation method.
    #[must_use]
    pub fn describe(&self) -> &'static str {
        match self {
            InstallKind::Archive => "installed with install.sh",
            InstallKind::AppImage(_) => "AppImage",
            InstallKind::WindowsZip(_) => "Windows portable zip",
            InstallKind::Source => {
                "source build — updates are for installed builds (install.sh, AppImage, or Windows zip)"
            }
        }
    }
}

fn installed_binary() -> Result<PathBuf> {
    let home = crate::config::home_dir().context("HOME is not set")?;
    Ok(home.join(".local/bin/hmtl"))
}

fn staging_dir() -> Result<PathBuf> {
    Ok(crate::config::cache_base_dir()?.join("hmtl").join("update"))
}

#[cfg_attr(
    not(any(target_os = "windows", test)),
    expect(dead_code, reason = "used by Windows install_kind detection and tests")
)]
fn is_cargo_build_exe(exe: &Path) -> bool {
    let normalized = exe.to_string_lossy().replace('\\', "/");
    normalized.contains("/target/debug/") || normalized.contains("/target/release/")
}

/// Detects how the running `hmtl` binary was installed.
#[must_use]
pub fn install_kind() -> InstallKind {
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok().or(Some(p)));

    #[cfg(target_os = "windows")]
    {
        if let Some(exe) = exe
            && !is_cargo_build_exe(&exe)
        {
            return InstallKind::WindowsZip(exe);
        }
        InstallKind::Source
    }

    #[cfg(not(target_os = "windows"))]
    {
        // $APPIMAGE is inherited by child processes; only trust it when our executable
        // resides inside the mounted $APPDIR.
        if let (Some(appimage), Some(appdir)) =
            (std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR"))
            && let (Some(exe), Ok(appdir)) = (&exe, Path::new(&appdir).canonicalize())
            && exe.starts_with(appdir)
        {
            return InstallKind::AppImage(PathBuf::from(appimage));
        }
        if let (Some(exe), Ok(bin)) = (&exe, installed_binary())
            && let Ok(canon_bin) = bin.canonicalize()
            && *exe == canon_bin
        {
            return InstallKind::Archive;
        }
        InstallKind::Source
    }
}

/// Returns the compiled package version.
#[must_use]
pub fn current_version() -> &'static str {
    CURRENT
}

/// Metadata for a newer verified release asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub asset_name: String,
    pub asset_url: String,
    pub sig_url: String,
    pub digest: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ReleaseJson {
    tag_name: String,
    #[serde(default)]
    assets: Vec<AssetJson>,
}

#[derive(Debug, Clone, Deserialize)]
struct AssetJson {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

/// Shared atomic download progress counters.
#[derive(Debug, Default)]
pub struct Progress {
    received: AtomicU64,
    total: AtomicU64,
}

impl Progress {
    /// Bytes received so far.
    #[must_use]
    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }

    /// Total expected bytes, if reported by the server.
    #[must_use]
    pub fn total(&self) -> Option<u64> {
        Some(self.total.load(Ordering::Relaxed)).filter(|&t| t > 0)
    }

    /// Fraction complete in `0.0..=1.0` when total size is known.
    #[must_use]
    pub fn fraction(&self) -> Option<f32> {
        self.total()
            .map(|total| (self.received() as f32 / total as f32).clamp(0.0, 1.0))
    }

    /// Formats progress as `"35 % · 3.5 / 10.0 MB"` or `"3.5 MB"` when total is unknown.
    #[must_use]
    pub fn format_progress(&self) -> String {
        let mb = |bytes: u64| bytes as f64 / 1_000_000.0;
        match (self.fraction(), self.total()) {
            (Some(fraction), Some(total)) => {
                format!(
                    "{:.0} % · {:.1} / {:.1} MB",
                    fraction * 100.0,
                    mb(self.received()),
                    mb(total)
                )
            }
            _ => format!("{:.1} MB", mb(self.received())),
        }
    }
}

fn build_client(timeout: Duration) -> Result<Client> {
    Client::builder()
        .user_agent(format!("hmtl/{CURRENT}"))
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(timeout)
        .build()
        .context("creating HTTP client")
}

fn has_update_url_override() -> bool {
    std::env::var_os(UPDATE_URL_ENV).is_some_and(|v| !v.is_empty())
}

fn validate_url(url: &str, allow_non_https: bool, pinned_prefix: Option<&str>) -> Result<()> {
    if !allow_non_https && !url.starts_with("https://") {
        bail!("refusing non-HTTPS update URL");
    }
    if let Some(prefix) = pinned_prefix
        && !allow_non_https
        && !url.starts_with(prefix)
    {
        bail!("refusing unpinned release asset URL: {url}");
    }
    Ok(())
}

/// Checks GitHub (or `HMTL_UPDATE_URL`) for a newer release matching `kind`.
///
/// # Errors
///
/// Returns an error if the HTTP request fails, returns a non-success status,
/// or yields invalid JSON.
pub fn check(kind: &InstallKind) -> Result<Option<UpdateInfo>> {
    if *kind == InstallKind::Source {
        return Ok(None);
    }

    let allow_override = has_update_url_override();
    let url = std::env::var(UPDATE_URL_ENV)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| LATEST_RELEASE.to_owned());
    validate_url(&url, allow_override, None)?;

    let release: ReleaseJson = build_client(METADATA_TIMEOUT)?
        .get(&url)
        .send()
        .context("reaching GitHub releases")?
        .error_for_status()
        .context("GitHub returned an error")?
        .json()
        .context("parsing release metadata")?;

    Ok(pick_update(&release, kind, CURRENT, allow_override))
}

fn pick_update(
    release: &ReleaseJson,
    kind: &InstallKind,
    current: &str,
    allow_unpinned: bool,
) -> Option<UpdateInfo> {
    let latest = parse_version(&release.tag_name)?;
    if latest <= parse_version(current)? {
        return None;
    }

    let version = release.tag_name.trim().trim_start_matches('v').to_owned();
    let asset_name = match kind {
        InstallKind::Archive => format!("hmtl-{version}-x86_64.tar.gz"),
        InstallKind::AppImage(_) => format!("hmtl-{version}-x86_64.AppImage"),
        InstallKind::WindowsZip(_) => format!("hmtl-{version}-x86_64-windows.zip"),
        InstallKind::Source => return None,
    };
    let sig_name = format!("{asset_name}.sig");

    let asset = release.assets.iter().find(|a| a.name == asset_name)?;
    let sig = release.assets.iter().find(|a| a.name == sig_name)?;

    validate_url(
        &asset.browser_download_url,
        allow_unpinned,
        Some(PINNED_DOWNLOAD_PREFIX),
    )
    .ok()?;
    validate_url(
        &sig.browser_download_url,
        allow_unpinned,
        Some(PINNED_DOWNLOAD_PREFIX),
    )
    .ok()?;

    Some(UpdateInfo {
        version,
        asset_name,
        asset_url: asset.browser_download_url.clone(),
        sig_url: sig.browser_download_url.clone(),
        digest: asset.digest.as_deref().and_then(parse_sha256_digest),
    })
}

/// Parses `"1.2.3"` / `"v1.2.3"` into `(major, minor, patch)`.
fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.trim().trim_start_matches('v').splitn(3, '.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts
        .next()?
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    Some((major, minor, patch))
}

/// Parses `"sha256:<64 hex chars>"` into lowercase hex.
fn parse_sha256_digest(raw: &str) -> Option<String> {
    let hex = raw.trim().strip_prefix("sha256:")?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(hex.to_ascii_lowercase())
}

fn decode_public_key() -> Result<[u8; 32]> {
    let bytes = STANDARD
        .decode(RELEASE_PUBLIC_KEY_B64)
        .context("decoding embedded release public key")?;
    let key: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("embedded release public key must be 32 bytes"))?;
    Ok(key)
}

fn verify_ed25519(payload: &[u8], sig: &[u8], pubkey: &[u8; 32]) -> Result<()> {
    if sig.len() != ED25519_SIG_LEN {
        bail!(
            "invalid signature length: expected {ED25519_SIG_LEN} bytes, got {}",
            sig.len()
        );
    }
    UnparsedPublicKey::new(&ED25519, pubkey)
        .verify(payload, sig)
        .map_err(|_| anyhow::anyhow!("Ed25519 signature verification failed"))
}

fn download_signature(url: &str, allow_unpinned: bool) -> Result<Vec<u8>> {
    validate_url(url, allow_unpinned, Some(PINNED_DOWNLOAD_PREFIX))?;
    let resp = build_client(METADATA_TIMEOUT)?
        .get(url)
        .send()
        .context("downloading release signature")?
        .error_for_status()
        .context("downloading release signature")?;

    let mut buf = Vec::with_capacity(ED25519_SIG_LEN);
    let mut limited = resp.take((MAX_SIG_BYTES + 1) as u64);
    limited
        .read_to_end(&mut buf)
        .context("reading release signature")?;
    if buf.len() > MAX_SIG_BYTES {
        bail!("signature exceeds {MAX_SIG_BYTES} byte limit");
    }
    if buf.len() != ED25519_SIG_LEN {
        bail!(
            "unexpected signature size: expected {ED25519_SIG_LEN} bytes, got {}",
            buf.len()
        );
    }
    Ok(buf)
}

fn download_verified_asset(
    info: &UpdateInfo,
    to: &Path,
    progress: &Progress,
    allow_unpinned: bool,
) -> Result<()> {
    validate_url(
        &info.asset_url,
        allow_unpinned,
        Some(PINNED_DOWNLOAD_PREFIX),
    )?;

    let sig = download_signature(&info.sig_url, allow_unpinned)?;

    let mut resp = build_client(DOWNLOAD_TIMEOUT)?
        .get(&info.asset_url)
        .send()
        .context("downloading update asset")?
        .error_for_status()
        .context("downloading update asset")?;

    if let Some(len) = resp.content_length()
        && len > MAX_ASSET_BYTES
    {
        bail!("update asset exceeds {MAX_ASSET_BYTES} byte limit");
    }

    progress
        .total
        .store(resp.content_length().unwrap_or(0), Ordering::Relaxed);
    progress.received.store(0, Ordering::Relaxed);

    let stream_res = (|| -> Result<String> {
        let file = File::create(to).with_context(|| format!("creating {}", to.display()))?;
        let mut writer = BufWriter::new(file);
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut total_read: u64 = 0;

        loop {
            let n = resp.read(&mut buf).context("reading update stream")?;
            if n == 0 {
                break;
            }
            total_read = total_read
                .checked_add(n as u64)
                .context("update size overflow")?;
            if total_read > MAX_ASSET_BYTES {
                bail!("update asset exceeds {MAX_ASSET_BYTES} byte limit");
            }
            writer
                .write_all(&buf[..n])
                .with_context(|| format!("writing {}", to.display()))?;
            hasher.update(&buf[..n]);
            progress.received.store(total_read, Ordering::Relaxed);
        }
        writer
            .flush()
            .with_context(|| format!("flushing {}", to.display()))?;
        let digest = hasher.finalize();
        Ok(format!("{digest:x}"))
    })();

    let actual_hex = match stream_res {
        Ok(hex) => hex,
        Err(err) => {
            let _ = fs::remove_file(to);
            return Err(err);
        }
    };

    if let Some(expected_hex) = &info.digest
        && actual_hex != *expected_hex
    {
        let _ = fs::remove_file(to);
        bail!("SHA-256 mismatch: expected {expected_hex}, got {actual_hex}");
    }

    let bytes =
        fs::read(to).with_context(|| format!("reading {} for verification", to.display()))?;
    let pubkey = decode_public_key()?;
    if let Err(err) = verify_ed25519(&bytes, &sig, &pubkey) {
        let _ = fs::remove_file(to);
        return Err(err);
    }

    Ok(())
}

/// Downloads, verifies (SHA-256 + Ed25519), and applies the update for `kind`.
///
/// # Errors
///
/// Returns an error if `kind` is [`InstallKind::Source`], download fails,
/// digest or signature verification fails, or replacing the install fails.
pub fn apply(info: &UpdateInfo, kind: &InstallKind, progress: &Progress) -> Result<()> {
    let allow_unpinned = has_update_url_override();
    match kind {
        InstallKind::Archive => apply_archive(info, progress, allow_unpinned),
        InstallKind::AppImage(path) => apply_appimage(path, info, progress, allow_unpinned),
        InstallKind::WindowsZip(path) => apply_windows_zip(path, info, progress, allow_unpinned),
        InstallKind::Source => bail!("updates apply to installed builds only"),
    }
}

fn apply_archive(info: &UpdateInfo, progress: &Progress, allow_unpinned: bool) -> Result<()> {
    let staging = staging_dir()?;
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)
        .with_context(|| format!("creating staging directory {}", staging.display()))?;

    let result = install_from_archive(info, &staging, progress, allow_unpinned);
    let _ = fs::remove_dir_all(&staging);
    result
}

fn install_from_archive(
    info: &UpdateInfo,
    staging: &Path,
    progress: &Progress,
    allow_unpinned: bool,
) -> Result<()> {
    let part = staging.join("update.tar.gz.part");
    download_verified_asset(info, &part, progress, allow_unpinned)?;

    let status = Command::new("tar")
        .arg("-xzf")
        .arg(&part)
        .arg("-C")
        .arg(staging)
        .arg("--no-same-owner")
        .arg("--no-same-permissions")
        .status()
        .context("running tar")?;
    if !status.success() {
        bail!("couldn't unpack {}", info.asset_name);
    }

    let bundle = find_bundle(staging).context("update archive has no regular install.sh + hmtl")?;
    let out = Command::new("bash")
        .arg(bundle.join("install.sh"))
        .output()
        .context("running install.sh")?;
    if !out.status.success() {
        bail!(
            "install.sh failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn is_regular_non_symlink_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
}

/// Locates the folder containing regular (non-symlink) `install.sh` and `hmtl` files.
fn find_bundle(staging: &Path) -> Option<PathBuf> {
    let is_bundle = |dir: &Path| {
        is_regular_non_symlink_file(&dir.join("install.sh"))
            && is_regular_non_symlink_file(&dir.join("hmtl"))
    };
    if is_bundle(staging) {
        return Some(staging.to_path_buf());
    }
    fs::read_dir(staging)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_type()
                .map(|ft| ft.is_dir() && !ft.is_symlink())
                .unwrap_or(false)
        })
        .map(|entry| entry.path())
        .find(|dir| is_bundle(dir))
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .with_context(|| format!("setting permissions on {}", path.display()))
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> Result<()> {
    Ok(())
}

fn apply_appimage(
    target: &Path,
    info: &UpdateInfo,
    progress: &Progress,
    allow_unpinned: bool,
) -> Result<()> {
    let part = target.with_extension("AppImage.part");
    download_verified_asset(info, &part, progress, allow_unpinned)?;
    if let Err(err) = set_executable(&part) {
        let _ = fs::remove_file(&part);
        return Err(err);
    }
    if let Err(err) = fs::rename(&part, target).with_context(|| {
        format!(
            "replacing AppImage {} with {}",
            target.display(),
            part.display()
        )
    }) {
        let _ = fs::remove_file(&part);
        return Err(err);
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn apply_windows_zip(
    target: &Path,
    info: &UpdateInfo,
    progress: &Progress,
    allow_unpinned: bool,
) -> Result<()> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let staging = staging_dir()?;
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)
        .with_context(|| format!("creating staging directory {}", staging.display()))?;

    let result = (|| -> Result<()> {
        let zip_part = staging.join("update.zip.part");
        download_verified_asset(info, &zip_part, progress, allow_unpinned)?;

        let extract_dir = staging.join("extract");
        fs::create_dir_all(&extract_dir)
            .with_context(|| format!("creating extract directory {}", extract_dir.display()))?;

        let status = Command::new("tar")
            .arg("-xf")
            .arg(&zip_part)
            .arg("-C")
            .arg(&extract_dir)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .context("running tar to extract Windows update zip")?;
        if !status.success() {
            bail!("couldn't unpack {}", info.asset_name);
        }

        let new_exe = find_windows_exe(&extract_dir)
            .context("update zip does not contain a regular hmtl.exe")?;
        replace_file_with_rollback(target, &new_exe)
    })();

    let _ = fs::remove_dir_all(&staging);
    result
}

#[cfg(not(target_os = "windows"))]
fn apply_windows_zip(
    _target: &Path,
    _info: &UpdateInfo,
    _progress: &Progress,
    _allow_unpinned: bool,
) -> Result<()> {
    bail!("Windows zip updates only apply on Windows")
}

#[cfg_attr(
    not(any(target_os = "windows", test)),
    expect(dead_code, reason = "used by Windows self-update extraction and tests")
)]
fn find_windows_exe(extract_dir: &Path) -> Option<PathBuf> {
    let direct = extract_dir.join("hmtl.exe");
    if is_regular_non_symlink_file(&direct) {
        return Some(direct);
    }
    fs::read_dir(extract_dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_type()
                .map(|ft| ft.is_dir() && !ft.is_symlink())
                .unwrap_or(false)
        })
        .map(|entry| entry.path().join("hmtl.exe"))
        .find(|candidate| is_regular_non_symlink_file(candidate))
}

fn backup_path(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

#[cfg_attr(
    not(any(target_os = "windows", test)),
    expect(
        dead_code,
        reason = "used by Windows in-place binary replacement and tests"
    )
)]
fn replace_file_with_rollback(target: &Path, new_file: &Path) -> Result<()> {
    let backup = backup_path(target);
    let _ = fs::remove_file(&backup);

    fs::rename(target, &backup)
        .with_context(|| format!("backing up {} to {}", target.display(), backup.display()))?;

    let install_res = fs::rename(new_file, target).or_else(|_| {
        fs::copy(new_file, target)
            .map(|_| ())
            .with_context(|| format!("copying {} to {}", new_file.display(), target.display()))
    });

    if let Err(err) = install_res {
        let _ = fs::rename(&backup, target);
        return Err(err);
    }

    Ok(())
}

/// Silently removes a leftover `.old` binary from a previous in-place update.
pub fn clean_up_previous() {
    if let Ok(exe) = std::env::current_exe() {
        clean_up_previous_for(&exe);
    }
}

fn clean_up_previous_for(exe: &Path) {
    let _ = fs::remove_file(backup_path(exe));
}

/// Spawns the updated binary cleanly; the caller then exits.
///
/// # Errors
///
/// Returns an error if `kind` is [`InstallKind::Source`] or spawning fails.
pub fn relaunch(kind: &InstallKind) -> Result<()> {
    let program = match kind {
        InstallKind::Archive => installed_binary()?,
        InstallKind::AppImage(path) | InstallKind::WindowsZip(path) => path.clone(),
        InstallKind::Source => bail!("nothing to relaunch for source builds"),
    };
    Command::new(&program)
        .env_remove(crate::gui::GUI_CHILD_ENV)
        .spawn()
        .with_context(|| format!("starting {}", program.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    fn release(tag: &str, with_sig: bool) -> ReleaseJson {
        let v = tag.trim_start_matches('v');
        let archive = format!("hmtl-{v}-x86_64.tar.gz");
        let appimage = format!("hmtl-{v}-x86_64.AppImage");
        let windows_zip = format!("hmtl-{v}-x86_64-windows.zip");
        let mut assets = vec![
            AssetJson {
                name: archive.clone(),
                browser_download_url: format!("{PINNED_DOWNLOAD_PREFIX}{tag}/{archive}"),
                digest: Some(
                    "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                        .into(),
                ),
            },
            AssetJson {
                name: appimage.clone(),
                browser_download_url: format!("{PINNED_DOWNLOAD_PREFIX}{tag}/{appimage}"),
                digest: None,
            },
            AssetJson {
                name: windows_zip.clone(),
                browser_download_url: format!("{PINNED_DOWNLOAD_PREFIX}{tag}/{windows_zip}"),
                digest: None,
            },
        ];
        if with_sig {
            assets.push(AssetJson {
                name: format!("{archive}.sig"),
                browser_download_url: format!("{PINNED_DOWNLOAD_PREFIX}{tag}/{archive}.sig"),
                digest: None,
            });
            assets.push(AssetJson {
                name: format!("{appimage}.sig"),
                browser_download_url: format!("{PINNED_DOWNLOAD_PREFIX}{tag}/{appimage}.sig"),
                digest: None,
            });
            assets.push(AssetJson {
                name: format!("{windows_zip}.sig"),
                browser_download_url: format!("{PINNED_DOWNLOAD_PREFIX}{tag}/{windows_zip}.sig"),
                digest: None,
            });
        }
        ReleaseJson {
            tag_name: tag.into(),
            assets,
        }
    }

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(parse_version("v0.10.2"), Some((0, 10, 2)));
        assert_eq!(parse_version("1.2.3-rc1"), Some((1, 2, 3)));
        assert_eq!(parse_version("nightly"), None);
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
    }

    #[test]
    fn picks_exact_asset_and_sig_for_install_kind() {
        let info = pick_update(
            &release("v0.2.0", true),
            &InstallKind::Archive,
            "0.1.0",
            false,
        )
        .expect("archive update should be picked");
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.asset_name, "hmtl-0.2.0-x86_64.tar.gz");
        assert!(info.sig_url.ends_with(".tar.gz.sig"));
        assert_eq!(
            info.digest.as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );

        let app = pick_update(
            &release("v0.2.0", true),
            &InstallKind::AppImage(PathBuf::from("/tmp/hmtl.AppImage")),
            "0.1.0",
            false,
        )
        .expect("AppImage update should be picked");
        assert_eq!(app.asset_name, "hmtl-0.2.0-x86_64.AppImage");
        assert!(app.sig_url.ends_with(".AppImage.sig"));

        let win = pick_update(
            &release("v0.2.0", true),
            &InstallKind::WindowsZip(PathBuf::from(r"C:\Programs\hmtl\hmtl.exe")),
            "0.1.0",
            false,
        )
        .expect("Windows zip update should be picked");
        assert_eq!(win.asset_name, "hmtl-0.2.0-x86_64-windows.zip");
        assert!(win.sig_url.ends_with("-windows.zip.sig"));
    }

    #[test]
    fn rejects_missing_signature_asset() {
        assert!(
            pick_update(
                &release("v0.2.0", false),
                &InstallKind::Archive,
                "0.1.0",
                false
            )
            .is_none()
        );
    }

    #[test]
    fn rejects_unpinned_or_non_https_urls() {
        let mut rel = release("v0.2.0", true);
        rel.assets[0].browser_download_url = "https://evil.example.com/hmtl.tar.gz".into();
        assert!(pick_update(&rel, &InstallKind::Archive, "0.1.0", false).is_none());

        rel.assets[0].browser_download_url =
            "http://github.com/krakerz/How-Much-Token-Left/releases/download/v0.2.0/hmtl-0.2.0-x86_64.tar.gz".into();
        assert!(pick_update(&rel, &InstallKind::Archive, "0.1.0", false).is_none());

        // Override mode permits local test URLs.
        assert!(pick_update(&rel, &InstallKind::Archive, "0.1.0", true).is_some());
    }

    #[test]
    fn parses_sha256_digests() {
        assert_eq!(
            parse_sha256_digest(
                "sha256:ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef0123456789"
            ),
            Some("abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789".into())
        );
        assert_eq!(parse_sha256_digest("sha512:deadbeef"), None);
        assert_eq!(parse_sha256_digest("sha256:short"), None);
        assert_eq!(
            parse_sha256_digest(
                "sha256:zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"
            ),
            None
        );
    }

    #[test]
    fn progress_formats_known_and_unknown_sizes() {
        let progress = Progress::default();
        progress.received.store(3_500_000, Ordering::Relaxed);
        assert_eq!(progress.format_progress(), "3.5 MB");
        progress.total.store(10_000_000, Ordering::Relaxed);
        assert_eq!(progress.format_progress(), "35 % · 3.5 / 10.0 MB");
    }

    #[cfg(unix)]
    #[test]
    fn find_bundle_rejects_symlinks_and_finds_regular_bundle() {
        let dir = tempdir().unwrap();
        let sym_bundle = dir.path().join("hmtl-0.2.0-x86_64");
        fs::create_dir_all(&sym_bundle).unwrap();
        fs::write(sym_bundle.join("hmtl"), b"bin").unwrap();
        symlink("/etc/passwd", sym_bundle.join("install.sh")).unwrap();
        assert_eq!(find_bundle(dir.path()), None);

        fs::remove_file(sym_bundle.join("install.sh")).unwrap();
        fs::write(sym_bundle.join("install.sh"), b"#!/bin/sh\n").unwrap();
        assert_eq!(find_bundle(dir.path()), Some(sym_bundle));
    }

    #[test]
    fn embedded_public_key_decodes_to_32_bytes() {
        let key = decode_public_key().expect("embedded key should decode");
        assert_eq!(key.len(), 32);
    }

    #[test]
    fn ed25519_verify_accepts_valid_and_rejects_tamper_and_short_sig() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pubkey: [u8; 32] = pair.public_key().as_ref().try_into().unwrap();

        let payload = b"hmtl release payload";
        let sig = pair.sign(payload);
        assert!(verify_ed25519(payload, sig.as_ref(), &pubkey).is_ok());

        let mut tampered = payload.to_vec();
        tampered[0] ^= 0xff;
        assert!(verify_ed25519(&tampered, sig.as_ref(), &pubkey).is_err());

        assert!(verify_ed25519(payload, &sig.as_ref()[..63], &pubkey).is_err());
    }

    #[test]
    fn is_cargo_build_exe_detects_target_dirs() {
        assert!(is_cargo_build_exe(Path::new(
            r"C:\Projects\hmtl\target\debug\hmtl.exe"
        )));
        assert!(is_cargo_build_exe(Path::new(
            r"C:\Projects\hmtl\target\release\hmtl.exe"
        )));
        assert!(!is_cargo_build_exe(Path::new(
            r"C:\Users\alice\AppData\Local\Programs\hmtl\hmtl.exe"
        )));
    }

    #[test]
    fn replace_file_with_rollback_succeeds_and_rolls_back_on_error() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("hmtl.exe");
        let new_file = dir.path().join("new_hmtl.exe");
        fs::write(&target, b"old-binary").unwrap();
        fs::write(&new_file, b"new-binary").unwrap();

        replace_file_with_rollback(&target, &new_file).expect("replacement should succeed");
        assert_eq!(fs::read(&target).unwrap(), b"new-binary");
        assert!(backup_path(&target).exists());

        clean_up_previous_for(&target);
        assert!(!backup_path(&target).exists());

        // Missing new_file triggers rollback of target from .old.
        let missing = dir.path().join("missing.exe");
        assert!(replace_file_with_rollback(&target, &missing).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"new-binary");
    }

    #[test]
    fn find_windows_exe_checks_direct_and_nested_dir() {
        let dir = tempdir().unwrap();
        let nested = dir.path().join("hmtl-0.2.0-x86_64-windows");
        fs::create_dir_all(&nested).unwrap();
        let exe = nested.join("hmtl.exe");
        fs::write(&exe, b"mz").unwrap();
        assert_eq!(find_windows_exe(dir.path()), Some(exe));
    }
}
