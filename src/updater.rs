//! Verified self-update from this project's GitHub releases.
//!
//! Flow: check the latest stable release → download the Windows ZIP → verify
//! SHA-256 (checksum file and/or GitHub digest) → extract into a temporary
//! folder → verify every file against `update-manifest.json` → start the new
//! executable with `--apply-update`, which waits for this process to exit,
//! backs up and replaces application files (never `data/`), rolls back on
//! failure and restarts the app.

use crate::platform::ProcessWait;
use crate::util::{self, hex, is_hex64};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const REPOSITORY: &str = "Gabriel-Barney/Empire-Mod-Manager-Rust";
pub const REPOSITORY_URL: &str = "https://github.com/Gabriel-Barney/Empire-Mod-Manager-Rust";
const MANIFEST_NAME: &str = "update-manifest.json";
const EXE_NAME: &str = "EmpireModManager.exe";
const MAX_ARCHIVE: u64 = 300 * 1024 * 1024;

/// Limits applied while extracting a downloaded package.
#[derive(Clone, Copy, Debug)]
struct ArchiveLimits {
    max_entries: usize,
    /// Budget for the declared and the actually written bytes of all entries.
    max_total: u64,
}

const ARCHIVE_LIMITS: ArchiveLimits = ArchiveLimits {
    max_entries: 4000,
    max_total: 1024 * 1024 * 1024,
};
/// Files a valid package must contain.
const REQUIRED_FILES: [&str; 1] = [EXE_NAME];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

pub fn current_version() -> Version {
    parse_version(env!("CARGO_PKG_VERSION")).expect("package version")
}

fn parse_version(text: &str) -> Result<Version, String> {
    let error = || "The release tag must use a stable version such as v1.2.0.".to_string();
    let value = text.trim_start_matches(['v', 'V']);
    let parts: Vec<&str> = value.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| !util::is_digits(p)) {
        return Err(error());
    }
    let n = |p: &str| p.parse::<u32>().map_err(|_| error());
    Ok(Version(n(parts[0])?, n(parts[1])?, n(parts[2])?))
}

#[derive(Clone, Debug, PartialEq)]
pub struct UpdateRelease {
    pub version: Version,
    pub tag: String,
    pub notes: String,
    pub page: String,
    pub archive: String,
    pub checksum: Option<String>,
    pub size: u64,
    pub archive_hash: Option<String>,
}

impl UpdateRelease {
    pub fn archive_name(&self) -> String {
        archive_name(self.version)
    }
}

fn archive_name(version: Version) -> String {
    format!("EmpireModManager-{version}-win-x64.zip")
}

/// Problems with the published release itself (as opposed to network errors).
#[derive(Debug)]
pub enum UpdateError {
    InvalidRelease(String),
    Other(String),
    /// The request was cancelled before it finished.
    Cancelled,
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::InvalidRelease(m) | UpdateError::Other(m) => f.write_str(m),
            UpdateError::Cancelled => f.write_str("The update was cancelled."),
        }
    }
}

fn invalid(message: impl Into<String>) -> UpdateError {
    UpdateError::InvalidRelease(message.into())
}

/// A response from the HTTP seam: status and a streaming body.
struct HttpResponse {
    status: u16,
    body: Box<dyn Read>,
}

/// Why a request produced no response.
#[derive(Debug)]
enum HttpFailure {
    TimedOut,
    Failed(String),
}

/// HTTPS GET requests, so release checks and downloads can be tested offline.
trait Http {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, HttpFailure>;
}

/// The production HTTPS client.
struct UreqHttp(ureq::Agent);

impl UreqHttp {
    fn new(timeout: Duration) -> Self {
        Self(
            ureq::Agent::config_builder()
                .timeout_global(Some(timeout))
                .http_status_as_error(false)
                .https_only(true)
                .user_agent(format!("EmpireModManager/{}", current_version()))
                .build()
                .into(),
        )
    }
}

impl Http for UreqHttp {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, HttpFailure> {
        let mut request = self.0.get(url);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = request.call().map_err(|e| match e {
            ureq::Error::Timeout(_) => HttpFailure::TimedOut,
            other => HttpFailure::Failed(other.to_string()),
        })?;
        let status = response.status().as_u16();
        Ok(HttpResponse {
            status,
            body: Box::new(response.into_body().into_reader()),
        })
    }
}

/// Operations on the local machine that installing an update depends on.
trait Host {
    /// Version resource of an executable.
    fn exe_version(&self, path: &Path) -> Option<(u16, u16, u16, u16)>;
    fn wait_for_exit(&self, pid: u32, started: u64, timeout_ms: u32) -> ProcessWait;
    /// Replace `target` with a copy of `source` through a temporary file.
    fn replace(&self, source: &Path, target: &Path) -> std::io::Result<()>;
    fn remove(&self, path: &Path) -> std::io::Result<()>;
    /// Start the installed version.
    fn restart(&self, job: &UpdateJob) -> std::io::Result<()>;
    /// Folder of the running executable.
    fn exe_dir(&self) -> Result<PathBuf, String>;
    /// Tell the user how the update ended.
    fn report(&self, text: &str);
    fn pause(&self, duration: Duration);
}

/// The real Windows host.
struct SystemHost;

impl Host for SystemHost {
    fn exe_version(&self, path: &Path) -> Option<(u16, u16, u16, u16)> {
        crate::platform::file_version(path)
    }
    fn wait_for_exit(&self, pid: u32, started: u64, timeout_ms: u32) -> ProcessWait {
        crate::platform::wait_for_process_exit(pid, started, timeout_ms)
    }
    fn replace(&self, source: &Path, target: &Path) -> std::io::Result<()> {
        replace_file(source, target)
    }
    fn remove(&self, path: &Path) -> std::io::Result<()> {
        fs::remove_file(path)
    }
    fn restart(&self, job: &UpdateJob) -> std::io::Result<()> {
        job.restart_command().spawn().map(|_| ())
    }
    fn exe_dir(&self) -> Result<PathBuf, String> {
        util::exe_dir()
    }
    fn report(&self, text: &str) {
        crate::platform::message_box("Empire Mod Manager update", text, true);
    }
    fn pause(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

// Sharing and lock failures (often a virus scanner or the exiting app) usually
// clear within seconds; the same rule protects JSON saves.
use crate::storage::transient;

const RETRY_ATTEMPTS: u32 = 20;
const RETRY_PAUSE: Duration = Duration::from_millis(250);

/// Repeat a file operation that is safe to repeat while it fails transiently,
/// for about five seconds at most.
fn retry(
    host: &dyn Host,
    mut operation: impl FnMut() -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut attempt = 1;
    loop {
        match operation() {
            Err(e) if transient(&e) && attempt < RETRY_ATTEMPTS => {
                attempt += 1;
                host.pause(RETRY_PAUSE);
            }
            result => return result,
        }
    }
}

pub fn check() -> Result<Option<UpdateRelease>, UpdateError> {
    check_with(&UreqHttp::new(Duration::from_secs(15)), current_version())
}

fn check_with(http: &dyn Http, current: Version) -> Result<Option<UpdateRelease>, UpdateError> {
    let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
    let mut response = http
        .get(
            &url,
            &[
                ("Accept", "application/vnd.github+json"),
                ("X-GitHub-Api-Version", "2022-11-28"),
            ],
        )
        .map_err(|e| {
            UpdateError::Other(match e {
                HttpFailure::TimedOut => "The update check timed out. Please try again.".into(),
                HttpFailure::Failed(message) => message,
            })
        })?;
    match response.status {
        404 => return Ok(None),
        403 | 429 => {
            return Err(UpdateError::Other(
                "GitHub is limiting update checks. Please try again later.".into(),
            ));
        }
        200..=299 => {}
        status => {
            return Err(UpdateError::Other(format!(
                "GitHub returned HTTP {status}."
            )));
        }
    }
    let mut body = String::new();
    response
        .body
        .read_to_string(&mut body)
        .map_err(|e| UpdateError::Other(e.to_string()))?;
    parse_release(&body, current)
}

fn parse_release(json: &str, current: Version) -> Result<Option<UpdateRelease>, UpdateError> {
    let release: serde_json::Value =
        serde_json::from_str(json).map_err(|e| invalid(e.to_string()))?;
    let flag = |name: &str| {
        release
            .get(name)
            .and_then(|v| v.as_bool())
            .ok_or_else(|| invalid(format!("Missing {name}.")))
    };
    if flag("draft")? || flag("prerelease")? {
        return Ok(None);
    }
    let tag = release
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let version = parse_version(&tag).map_err(invalid)?;
    if version <= current {
        return Ok(None);
    }
    let name = archive_name(version);
    let assets = release
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| invalid("The release has no assets."))?;
    let find = |expected: &str,
                required: bool|
     -> Result<Option<&serde_json::Value>, UpdateError> {
        let matches: Vec<_> = assets
            .iter()
            .filter(|a| {
                a.get("name").and_then(|v| v.as_str()) == Some(expected)
                    && a.get("state").and_then(|v| v.as_str()) == Some("uploaded")
            })
            .collect();
        if matches.is_empty() && !required {
            return Ok(None);
        }
        if matches.len() != 1 {
            return Err(invalid(format!(
                "The release is missing or has duplicate update files: {expected}. Please use the GitHub release page."
            )));
        }
        Ok(Some(matches[0]))
    };
    let asset_url = |asset: &serde_json::Value, expected: &str| -> Result<String, UpdateError> {
        let url = asset
            .get("browser_download_url")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let allowed = format!(
            "{REPOSITORY_URL}/releases/download/{}/{expected}",
            escape(&tag)
        );
        if url != allowed {
            return Err(invalid("Unexpected update download location."));
        }
        Ok(url.to_string())
    };
    let archive = find(&name, true)?.expect("required asset");
    let checksum_name = format!("{name}.sha256");
    let checksum = find(&checksum_name, false)?;
    let hash = archive
        .get("digest")
        .and_then(|v| v.as_str())
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| is_hex64(h))
        .map(str::to_string);
    if checksum.is_none() && hash.is_none() {
        return Err(invalid(
            "The published release has no SHA-256 checksum file or GitHub SHA-256 digest. The release publisher must provide one before it can be installed safely.",
        ));
    }
    let size = archive.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
    if size == 0 || size > MAX_ARCHIVE {
        return Err(invalid("The update ZIP has an unsupported size."));
    }
    Ok(Some(UpdateRelease {
        version,
        notes: release
            .get("body")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        page: format!("{REPOSITORY_URL}/releases/tag/{}", escape(&tag)),
        archive: asset_url(archive, &name)?,
        checksum: checksum.map(|c| asset_url(c, &checksum_name)).transpose()?,
        size,
        archive_hash: hash,
        tag,
    }))
}

fn escape(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

fn parse_checksum(text: &str, file_name: &str) -> Result<String, UpdateError> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.len() != 2 || !is_hex64(parts[0]) || parts[1].trim_start_matches('*') != file_name {
        return Err(invalid(
            "The update checksum is invalid or belongs to another file.",
        ));
    }
    Ok(parts[0].to_string())
}

#[derive(Debug, Clone)]
pub struct PreparedUpdate {
    pub work: PathBuf,
    pub stage: PathBuf,
    pub version: Version,
}

fn read_limited(
    reader: &mut impl Read,
    out: &mut impl Write,
    limit: u64,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<u64, UpdateError> {
    let mut buffer = vec![0u8; 81920];
    let mut total = 0u64;
    loop {
        checkpoint(cancel)?;
        let count = reader
            .read(&mut buffer)
            .map_err(|e| UpdateError::Other(e.to_string()))?;
        if count == 0 {
            return Ok(total);
        }
        total += count as u64;
        if total > limit {
            return Err(invalid("The update download exceeds its expected size."));
        }
        out.write_all(&buffer[..count])
            .map_err(|e| UpdateError::Other(e.to_string()))?;
        progress(total);
    }
}

/// Check the cooperative cancellation flag at a safe point.
fn checkpoint(cancel: &AtomicBool) -> Result<(), UpdateError> {
    if cancel.load(Ordering::Relaxed) {
        Err(UpdateError::Cancelled)
    } else {
        Ok(())
    }
}

/// Download, verify and stage `release`. `cancel` is checked between reads and
/// steps; a cancelled or failed preparation removes its temporary folder.
pub fn download(
    release: &UpdateRelease,
    progress: &dyn Fn(String),
    cancel: &AtomicBool,
) -> Result<PreparedUpdate, UpdateError> {
    let http = UreqHttp::new(Duration::from_secs(300));
    download_with(&http, &SystemHost, release, progress, cancel)
}

fn download_with(
    http: &dyn Http,
    host: &dyn Host,
    release: &UpdateRelease,
    progress: &dyn Fn(String),
    cancel: &AtomicBool,
) -> Result<PreparedUpdate, UpdateError> {
    let work = std::env::temp_dir().join(format!("EmpireModManager-update-{}", util::new_id()));
    fs::create_dir_all(&work).map_err(|e| UpdateError::Other(e.to_string()))?;
    let result = (|| {
        progress("Downloading and verifying the update…".into());
        let get = |url: &str| -> Result<HttpResponse, UpdateError> {
            let response = http.get(url, &[]).map_err(|e| {
                UpdateError::Other(match e {
                    HttpFailure::TimedOut => "The download timed out. Please try again.".into(),
                    HttpFailure::Failed(message) => message,
                })
            })?;
            if !(200..300).contains(&response.status) {
                return Err(UpdateError::Other(format!(
                    "Download failed with HTTP {}.",
                    response.status
                )));
            }
            Ok(response)
        };
        let mut hash = release.archive_hash.clone();
        if let Some(url) = &release.checksum {
            let mut response = get(url)?;
            let mut buffer = Vec::new();
            read_limited(&mut response.body, &mut buffer, 4096, cancel, |_| {})?;
            let file_hash =
                parse_checksum(&String::from_utf8_lossy(&buffer), &release.archive_name())?;
            if hash
                .as_ref()
                .is_some_and(|h| !h.eq_ignore_ascii_case(&file_hash))
            {
                return Err(invalid(
                    "The release checksum file does not match GitHub's SHA-256 digest.",
                ));
            }
            hash = Some(file_hash);
        }
        let hash = hash.filter(|h| is_hex64(h)).ok_or_else(|| {
            invalid("The release has no valid SHA-256 checksum to verify the update.")
        })?;
        checkpoint(cancel)?;
        let zip_path = work.join(release.archive_name());
        {
            let mut response = get(&release.archive)?;
            let mut file =
                fs::File::create(&zip_path).map_err(|e| UpdateError::Other(e.to_string()))?;
            let size = release.size;
            let received = read_limited(&mut response.body, &mut file, size, cancel, |total| {
                progress(format!("Downloading update… {}%", total * 100 / size));
            })?;
            if received != size {
                return Err(invalid("The update download is incomplete."));
            }
        }
        if !hash_file(&zip_path)?.eq_ignore_ascii_case(&hash) {
            return Err(invalid(
                "The update failed SHA-256 verification. Your current installation has not been changed.",
            ));
        }
        checkpoint(cancel)?;
        progress("Preparing the new version…".into());
        let stage = work.join("package");
        extract_with(&zip_path, &stage, release.version, ARCHIVE_LIMITS, host)?;
        checkpoint(cancel)?;
        Ok(PreparedUpdate {
            work: work.clone(),
            stage,
            version: release.version,
        })
    })();
    if result.is_err() {
        delete_work(&work);
    }
    result
}

fn hash_file(path: &Path) -> Result<String, UpdateError> {
    let mut file = fs::File::open(path).map_err(|e| UpdateError::Other(e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 81920];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|e| UpdateError::Other(e.to_string()))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hex(&hasher.finalize()))
}

/// Only remove our own temporary update folders.
pub fn delete_work(work: &Path) {
    let full = PathBuf::from(util::full_path(&work.to_string_lossy()));
    let temp = util::full_path(&std::env::temp_dir().to_string_lossy());
    let parent_ok = full
        .parent()
        .is_some_and(|p| same_path(p, Path::new(&temp)));
    let name = full
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let name_ok = name
        .strip_prefix("EmpireModManager-update-")
        .is_some_and(|id| {
            id.len() == 32
                && id
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        });
    if parent_ok && name_ok && full.is_dir() {
        let _ = fs::remove_dir_all(full);
    }
}

/// Lower-case path components of the normalised absolute path, so containment
/// works at drive and UNC roots and ignores case like Windows does.
fn path_components(path: &Path) -> Vec<String> {
    Path::new(&util::full_path(&path.to_string_lossy()))
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}

fn same_path(a: &Path, b: &Path) -> bool {
    path_components(a) == path_components(b)
}

/// True when `path` is strictly inside `root` (component-wise, case-insensitive).
fn is_within(root: &Path, path: &Path) -> bool {
    let (root, path) = (path_components(root), path_components(path));
    path.len() > root.len() && path.starts_with(&root)
}

/// Windows device names that cannot be used as file names, with any extension and
/// with the trailing spaces or dots Windows ignores (`CON .txt`, `com1.log`, `LPT¹`).
fn reserved_device_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or("");
    let stem = stem.trim_end_matches([' ', '.']).to_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let chars: Vec<char> = stem.chars().collect();
    let prefix: String = chars.iter().take(3).collect();
    (prefix == "COM" || prefix == "LPT")
        && chars.len() == 4
        && matches!(chars[3], '1'..='9' | '¹' | '²' | '³')
}

/// Reject `path` or any of its existing ancestors up to `root` when it is a link
/// or junction. Missing entries are fine; other metadata errors are reported.
fn reject_links(root: &Path, path: &Path) -> Result<(), UpdateError> {
    let mut current = path.to_path_buf();
    loop {
        match fs::symlink_metadata(&current) {
            Ok(metadata) if crate::platform::is_reparse_point(&metadata) => {
                return Err(invalid(
                    "The update cannot use symbolic links or junctions.",
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(UpdateError::Other(format!(
                    "{} could not be checked: {e}",
                    current.display()
                )));
            }
        }
        if same_path(&current, root) {
            return Ok(());
        }
        if !current.pop() {
            return Err(invalid("Invalid update folder."));
        }
    }
}

/// Resolve a manifest-relative path inside `root`, rejecting traversal, device
/// names, the personal `data` folder and links.
fn safe_path(root: &Path, relative: &str) -> Result<PathBuf, UpdateError> {
    if relative.trim().is_empty() || relative.contains(':') || relative.contains('\\') {
        return Err(invalid("Unsafe update file path."));
    }
    let parts: Vec<&str> = relative.split('/').collect();
    let reserved = reserved_device_name;
    let bad_char = |c: char| (c as u32) < 32 || "<>:\"/\\|?*".contains(c);
    if parts.iter().any(|p| {
        p.is_empty()
            || *p == "."
            || *p == ".."
            || p.ends_with(' ')
            || p.ends_with('.')
            || p.chars().any(bad_char)
            || reserved(p)
    }) || parts[0].eq_ignore_ascii_case("data")
    {
        return Err(invalid(
            "The update contains an unsafe or personal-data path.",
        ));
    }
    let mut full = root.to_path_buf();
    for p in &parts {
        full.push(p);
    }
    let full = PathBuf::from(util::full_path(&full.to_string_lossy()));
    if !is_within(root, &full) {
        return Err(invalid(
            "The update contains a file outside the application folder.",
        ));
    }
    reject_links(root, &full)?;
    Ok(full)
}

/// Extract into a new `stage` folder, which is removed again if anything fails.
fn extract_with(
    archive: &Path,
    stage: &Path,
    expected: Version,
    limits: ArchiveLimits,
    host: &dyn Host,
) -> Result<(), UpdateError> {
    if stage.exists() {
        return Err(UpdateError::Other(
            "The update staging folder already exists.".into(),
        ));
    }
    let result = extract_into(archive, stage, expected, limits, host);
    if result.is_err() {
        let _ = fs::remove_dir_all(stage);
    }
    result
}

fn extract_into(
    archive: &Path,
    stage: &Path,
    expected: Version,
    limits: ArchiveLimits,
    host: &dyn Host,
) -> Result<(), UpdateError> {
    let other = |e: &dyn std::fmt::Display| UpdateError::Other(e.to_string());
    let too_large = || invalid("The update package is too large.");
    let file = fs::File::open(archive).map_err(|e| other(&e))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| invalid(format!("The update ZIP is unreadable: {e}")))?;
    if zip.len() > limits.max_entries {
        return Err(too_large());
    }
    // Declared sizes first, rejecting as soon as the budget is exceeded.
    let mut declared = 0u64;
    for i in 0..zip.len() {
        let size = zip
            .by_index_raw(i)
            .map_err(|e| invalid(e.to_string()))?
            .size();
        declared = declared
            .checked_add(size)
            .filter(|total| *total <= limits.max_total)
            .ok_or_else(too_large)?;
    }
    let prefix = format!("EmpireModManager-{expected}-win-x64/");
    let mut seen = HashSet::new();
    let mut written = 0u64;
    fs::create_dir_all(stage).map_err(|e| other(&e))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| invalid(e.to_string()))?;
        // Compress-Archive writes backslashes on Windows; normalise before validation.
        let name = entry
            .name()
            .map_err(|e| invalid(e.to_string()))?
            .replace('\\', "/");
        let Some(relative) = name.strip_prefix(&prefix) else {
            return Err(invalid(
                "The update ZIP has an unexpected top-level folder.",
            ));
        };
        if relative.is_empty() {
            continue;
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(invalid("The update ZIP contains a link."));
        }
        if name.ends_with('/') {
            fs::create_dir_all(safe_path(stage, relative.trim_end_matches('/'))?)
                .map_err(|e| other(&e))?;
            continue;
        }
        if !seen.insert(relative.to_lowercase()) {
            return Err(invalid("The update ZIP contains duplicate file paths."));
        }
        let path = safe_path(stage, relative)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| other(&e))?;
        }
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| other(&e))?;
        // Enforce the budget against bytes actually produced, across all entries.
        let remaining = limits.max_total - written;
        let declared_size = entry.size();
        let copied = std::io::copy(&mut (&mut entry).take(remaining + 1), &mut out)
            .map_err(|e| invalid(format!("The update ZIP is damaged ({relative}): {e}")))?;
        if copied > remaining {
            return Err(too_large());
        }
        if copied != declared_size {
            return Err(invalid(format!(
                "The update ZIP entry is incomplete: {relative}"
            )));
        }
        written += copied;
        out.sync_all().map_err(|e| other(&e))?;
    }
    validate(stage, expected, host)?;
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct UpdateManifest {
    version: String,
    files: BTreeMap<String, String>,
}

fn list_files(root: &Path, dir: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        // Never descend into or list links; a package must be a plain tree.
        let metadata = fs::symlink_metadata(&path)?;
        if crate::platform::is_reparse_point(&metadata) {
            return Err(std::io::Error::other(format!(
                "The update package contains a link: {}",
                path.display()
            )));
        }
        if metadata.is_dir() {
            list_files(root, &path, out)?;
        } else {
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(relative);
        }
    }
    Ok(())
}

fn validate(
    stage: &Path,
    expected: Version,
    host: &dyn Host,
) -> Result<UpdateManifest, UpdateError> {
    let text = util::read_text(&stage.join(MANIFEST_NAME))
        .map_err(|_| invalid("The update manifest is missing."))?;
    let manifest: UpdateManifest =
        serde_json::from_str(&text).map_err(|_| invalid("The update manifest is missing."))?;
    if manifest.version != expected.to_string()
        || manifest.files.is_empty()
        || manifest.files.len() > 4000
    {
        return Err(invalid(
            "The update manifest has an unexpected version or file list.",
        ));
    }
    let mut names = HashSet::new();
    for (name, hash) in &manifest.files {
        if !names.insert(name.to_lowercase())
            || name.eq_ignore_ascii_case(MANIFEST_NAME)
            || !is_hex64(hash)
        {
            return Err(invalid(
                "The update manifest contains invalid files or hashes.",
            ));
        }
        if !hash_file(&safe_path(stage, name)?)?.eq_ignore_ascii_case(hash) {
            return Err(invalid(format!(
                "An extracted update file failed verification: {name}"
            )));
        }
    }
    for required in REQUIRED_FILES {
        if !names.contains(&required.to_lowercase()) {
            return Err(invalid(
                "The update package is missing required application files.",
            ));
        }
    }
    let mut actual = Vec::new();
    list_files(stage, stage, &mut actual).map_err(|e| invalid(e.to_string()))?;
    let actual: HashSet<String> = actual
        .into_iter()
        .filter(|p| !p.eq_ignore_ascii_case(MANIFEST_NAME))
        .map(|p| p.to_lowercase())
        .collect();
    if actual != names {
        return Err(invalid(
            "The update package contains files not listed in its manifest.",
        ));
    }
    let version = host.exe_version(&stage.join(EXE_NAME));
    if !version.is_some_and(|(a, b, c, _)| {
        (a as u32, b as u32, c as u32) == (expected.0, expected.1, expected.2)
    }) {
        return Err(invalid(
            "The packaged executable version does not match the release.",
        ));
    }
    Ok(manifest)
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
struct UpdateJob {
    stage: String,
    /// The installation folder that contains the running executable.
    target: String,
    work: String,
    version: String,
    parent_id: u32,
    parent_started: u64,
    /// Absolute data folder when `EMPIRE_MOD_MANAGER_HOME` was set, so the restarted
    /// app keeps using the same data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data_home: Option<String>,
}

/// The process that requested the update, identified by id and creation time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ParentProcess {
    id: u32,
    started: u64,
}

impl ParentProcess {
    fn current() -> Result<Self, String> {
        let started = crate::platform::current_process_start().ok_or_else(|| {
            "Windows could not identify this program's process, so the update was not started."
                .to_string()
        })?;
        Ok(Self {
            id: std::process::id(),
            started,
        })
    }
}

impl UpdateJob {
    /// Describe the hand-off of `prepared` to the helper. `install_dir` is the
    /// executable's folder, independent of where `data` lives.
    fn new(
        prepared: &PreparedUpdate,
        install_dir: &Path,
        data_home: Option<&Path>,
        parent: ParentProcess,
    ) -> Result<Self, String> {
        if parent.id == 0 || parent.started == 0 {
            return Err(
                "Windows could not identify this program's process, so the update was not started."
                    .into(),
            );
        }
        Ok(Self {
            stage: prepared.stage.to_string_lossy().into(),
            target: util::full_path(&install_dir.to_string_lossy()),
            work: prepared.work.to_string_lossy().into(),
            version: prepared.version.to_string(),
            parent_id: parent.id,
            parent_started: parent.started,
            data_home: data_home.map(|h| util::full_path(&h.to_string_lossy())),
        })
    }

    /// Apply the data location to a child process.
    fn apply_home(&self, command: &mut std::process::Command) {
        if let Some(home) = &self.data_home {
            command.env(util::HOME_VARIABLE, home);
        }
    }

    fn helper_command(&self, job_path: &Path) -> std::process::Command {
        let mut command = std::process::Command::new(Path::new(&self.stage).join(EXE_NAME));
        command
            .arg("--apply-update")
            .arg(job_path)
            .current_dir(&self.stage);
        self.apply_home(&mut command);
        command
    }

    fn restart_command(&self) -> std::process::Command {
        let mut command = std::process::Command::new(Path::new(&self.target).join(EXE_NAME));
        command
            .arg("--updated")
            .arg(&self.work)
            .current_dir(&self.target);
        self.apply_home(&mut command);
        command
    }
}

impl PreparedUpdate {
    /// Start the downloaded executable as the installer for this installation.
    pub fn start_installer(&self) -> Result<(), String> {
        let install_dir = util::exe_dir()?;
        let job = UpdateJob::new(
            self,
            &install_dir,
            util::home_override().as_deref(),
            ParentProcess::current()?,
        )?;
        let path = self.work.join("job.json");
        fs::write(
            &path,
            serde_json::to_string(&job).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        job.helper_command(&path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("The updater could not be started: {e}"))
    }
}

/// Explain a parent-process wait that does not allow replacing files.
fn wait_failure(outcome: ProcessWait) -> String {
    use ProcessWait::*;
    match outcome {
        Timeout => "The program is still running. Close it before trying the update again.",
        AccessDenied => {
            "Windows denied access to the running program, so the update could not confirm it closed."
        }
        InvalidIdentity => "The update job does not identify the program that started it.",
        QueryFailed | WaitFailed => {
            "The update could not confirm that the program closed. Try the update again."
        }
        Exited | Reused => "",
    }
    .into()
}

enum InstallerFailure {
    /// Nothing or only restorable files changed.
    NotInstalled(String),
    /// The new version is installed but could not be started.
    RestartFailed(String),
}

/// Entry point for `--apply-update <job.json>`, run from the staged new version.
pub fn run_installer(job_path: &str) -> i32 {
    run_installer_with(job_path, &SystemHost)
}

fn run_installer_with(job_path: &str, host: &dyn Host) -> i32 {
    let mut job: Option<UpdateJob> = None;
    let not_installed = InstallerFailure::NotInstalled;
    let result = (|| -> Result<(), InstallerFailure> {
        let loaded: UpdateJob = serde_json::from_str(
            &util::read_text(Path::new(job_path)).map_err(|e| not_installed(e.to_string()))?,
        )
        .map_err(|_| not_installed("The update job is missing.".into()))?;
        let here = host.exe_dir().map_err(not_installed)?;
        let stage = Path::new(&loaded.stage);
        let expected_job = Path::new(&loaded.work).join("job.json");
        if !same_path(stage, &here)
            || !stage
                .parent()
                .is_some_and(|p| same_path(p, Path::new(&loaded.work)))
            || !same_path(Path::new(job_path), &expected_job)
        {
            return Err(not_installed(
                "The updater was started from an unexpected location.".into(),
            ));
        }
        job = Some(loaded);
        let job = job.as_ref().unwrap();
        let outcome = host.wait_for_exit(job.parent_id, job.parent_started, 90_000);
        if !outcome.confirmed_gone() {
            return Err(not_installed(wait_failure(outcome)));
        }
        let version = parse_version(&job.version).map_err(not_installed)?;
        install(
            Path::new(&job.stage),
            Path::new(&job.target),
            &Path::new(&job.work).join("backup"),
            version,
            host,
        )
        .map_err(|e| not_installed(e.to_string()))?;
        host.restart(job).map_err(|e| {
            InstallerFailure::RestartFailed(format!(
                "Version {version} was installed, but it could not be restarted ({e}). Open {} manually.",
                Path::new(&job.target).join(EXE_NAME).display()
            ))
        })?;
        Ok(())
    })();
    let (message, text) = match result {
        Ok(()) => return 0,
        Err(InstallerFailure::NotInstalled(message)) => {
            let text = format!("The update could not be completed.\n\n{message}");
            (message, text)
        }
        Err(InstallerFailure::RestartFailed(message)) => {
            let text = format!("The update was installed.\n\n{message}");
            (message, text)
        }
    };
    let mut text = text;
    if let Some(job) = &job {
        let _ = fs::write(Path::new(&job.work).join("update-error.txt"), &message);
        text.push_str(&format!(
            "\n\nUpdate files and any backup are in:\n{}",
            job.work
        ));
    }
    host.report(&text);
    1
}

/// Replace application files in `target` with the verified `stage` copy,
/// backing up existing files first and restoring them if anything fails.
/// Backups are kept whenever a restore fails.
fn install(
    stage: &Path,
    target: &Path,
    backup: &Path,
    expected: Version,
    host: &dyn Host,
) -> Result<(), UpdateError> {
    let other = |e: &dyn std::fmt::Display| UpdateError::Other(e.to_string());
    let manifest = validate(stage, expected, host)?;
    if same_path(stage, target)
        || is_within(stage, target)
        || is_within(target, stage)
        || !target.join(EXE_NAME).is_file()
    {
        return Err(invalid(
            "The update target is not an existing separate installation.",
        ));
    }
    let mut paths: Vec<String> = manifest.files.keys().cloned().collect();
    paths.push(MANIFEST_NAME.into());
    let mut existing = HashSet::new();
    // Back up and check access to every destination before replacing anything.
    for relative in &paths {
        let path = safe_path(target, relative)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| other(&e))?;
        }
        if path.is_file() {
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .map_err(|e| other(&e))?;
            let saved = safe_path(backup, relative)?;
            if let Some(parent) = saved.parent() {
                fs::create_dir_all(parent).map_err(|e| other(&e))?;
            }
            fs::copy(&path, &saved).map_err(|e| other(&e))?;
            existing.insert(relative.clone());
        } else {
            let probe = path.with_file_name(format!(".update-probe-{}", util::new_id()));
            fs::File::create(&probe).map_err(|e| other(&e))?;
            let _ = fs::remove_file(&probe);
        }
    }
    let mut changed: Vec<String> = Vec::new();
    let failure = (|| -> Result<(), String> {
        for relative in &paths {
            let source = safe_path(stage, relative).map_err(|e| e.to_string())?;
            let destination = safe_path(target, relative).map_err(|e| e.to_string())?;
            // A failed attempt leaves the destination unchanged.
            retry(host, || host.replace(&source, &destination))
                .map_err(|e| format!("{relative}: {e}"))?;
            changed.push(relative.clone());
        }
        Ok(())
    })();
    if let Err(failure) = failure {
        let mut rollback_errors = Vec::new();
        for relative in changed.iter().rev() {
            let restore = (|| -> Result<(), String> {
                let path = safe_path(target, relative).map_err(|e| e.to_string())?;
                if existing.contains(relative) {
                    let saved = safe_path(backup, relative).map_err(|e| e.to_string())?;
                    retry(host, || host.replace(&saved, &path))
                } else {
                    retry(host, || host.remove(&path))
                }
                .map_err(|e| format!("{relative}: {e}"))
            })();
            if let Err(e) = restore {
                rollback_errors.push(e);
            }
        }
        if !rollback_errors.is_empty() {
            return Err(UpdateError::Other(format!(
                "Some files could not be restored. Close all copies of the app and restore the backup from {}\n{failure}",
                backup.display()
            )));
        }
        return Err(UpdateError::Other(format!(
            "The previous application files were restored. {failure}"
        )));
    }
    Ok(())
}

fn replace_file(source: &Path, target: &Path) -> std::io::Result<()> {
    let temporary = target.with_file_name(format!(
        "{}.update-{}",
        target
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        util::new_id()
    ));
    let result = fs::copy(source, &temporary).and_then(|_| fs::rename(&temporary, target));
    if temporary.exists() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// After restarting with `--updated <work>`, remove the temporary folder later.
pub fn cleanup_after_restart(work: String) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(10));
        delete_work(Path::new(&work));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release_json(tag: &str, digest: bool, checksum: bool) -> String {
        let version = tag.trim_start_matches('v');
        let name = format!("EmpireModManager-{version}-win-x64.zip");
        let base = format!("{REPOSITORY_URL}/releases/download/{tag}");
        let mut assets = vec![format!(
            r#"{{"name":"{name}","state":"uploaded","size":1000,"browser_download_url":"{base}/{name}"{}}}"#,
            if digest {
                format!(r#","digest":"sha256:{}""#, "a".repeat(64))
            } else {
                String::new()
            }
        )];
        if checksum {
            assets.push(format!(
                r#"{{"name":"{name}.sha256","state":"uploaded","size":90,"browser_download_url":"{base}/{name}.sha256"}}"#
            ));
        }
        format!(
            r#"{{"draft":false,"prerelease":false,"tag_name":"{tag}","body":"Notes","assets":[{}]}}"#,
            assets.join(",")
        )
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.2.3").unwrap(), Version(1, 2, 3));
        assert!(parse_version("1.2").is_err());
        assert!(parse_version("1.2.3-beta").is_err());
        assert!(Version(1, 10, 0) > Version(1, 9, 9));
    }

    #[test]
    fn release_parsing() {
        let current = Version(2, 0, 0);
        let release = parse_release(&release_json("v2.1.0", true, false), current)
            .unwrap()
            .unwrap();
        assert_eq!(release.version, Version(2, 1, 0));
        assert_eq!(
            release.archive_hash.as_deref(),
            Some("a".repeat(64).as_str())
        );
        assert!(release.checksum.is_none());
        assert!(
            parse_release(&release_json("v2.1.0", false, true), current)
                .unwrap()
                .unwrap()
                .checksum
                .is_some()
        );
        assert!(matches!(
            parse_release(&release_json("v2.1.0", false, false), current),
            Err(UpdateError::InvalidRelease(_))
        ));
        assert!(
            parse_release(&release_json("v2.0.0", true, false), current)
                .unwrap()
                .is_none()
        );
        let moved =
            release_json("v2.1.0", true, false).replace("/releases/download/", "/elsewhere/");
        assert!(parse_release(&moved, current).is_err());
        let draft =
            release_json("v2.1.0", true, false).replace(r#""draft":false"#, r#""draft":true"#);
        assert!(parse_release(&draft, current).unwrap().is_none());
    }

    #[test]
    fn checksums() {
        let hash = "b".repeat(64);
        assert_eq!(
            parse_checksum(&format!("{hash}  file.zip\n"), "file.zip").unwrap(),
            hash
        );
        assert_eq!(
            parse_checksum(&format!("{hash} *file.zip"), "file.zip").unwrap(),
            hash
        );
        assert!(parse_checksum(&format!("{hash}  other.zip"), "file.zip").is_err());
    }

    #[test]
    fn unsafe_paths_rejected() {
        let root = std::env::temp_dir().join(format!("emm-safe-{}", util::new_id()));
        fs::create_dir_all(&root).unwrap();
        assert!(safe_path(&root, "EmpireModManager.exe").is_ok());
        assert!(safe_path(&root, "docs/README.md").is_ok());
        for bad in [
            "../x",
            "data/presets.json",
            "DATA/x",
            "a\\b",
            "C:/x",
            "con.txt",
            "a/./b",
            "trail.",
            "",
        ] {
            assert!(safe_path(&root, bad).is_err(), "{bad} should be rejected");
        }
    }
}

#[cfg(test)]
mod fakes {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    /// How often a write to a file name fails before it succeeds.
    #[derive(Clone, Copy)]
    pub enum Fault {
        /// Windows sharing violations, `n` times.
        Locked(u32),
        /// A permanent failure.
        Broken,
    }

    /// A host with a fixed executable version and injectable file faults.
    pub struct FakeHost {
        pub version: Option<(u16, u16, u16, u16)>,
        pub exe_dir: PathBuf,
        pub wait: ProcessWait,
        /// Faults when installing from the stage, by file name.
        pub install_faults: RefCell<HashMap<String, Fault>>,
        /// Faults when restoring from the backup, by file name.
        pub restore_faults: RefCell<HashMap<String, Fault>>,
        pub restart_fails: bool,
        pub restarts: Cell<u32>,
        pub reports: RefCell<Vec<String>>,
        pub pauses: Cell<u32>,
    }

    impl FakeHost {
        pub fn new(version: Version) -> Self {
            Self {
                version: Some((version.0 as u16, version.1 as u16, version.2 as u16, 0)),
                exe_dir: PathBuf::new(),
                wait: ProcessWait::Exited,
                install_faults: RefCell::default(),
                restore_faults: RefCell::default(),
                restart_fails: false,
                restarts: Cell::new(0),
                reports: RefCell::default(),
                pauses: Cell::new(0),
            }
        }

        pub fn fail_install(&self, name: &str, fault: Fault) {
            self.install_faults.borrow_mut().insert(name.into(), fault);
        }

        pub fn fail_restore(&self, name: &str, fault: Fault) {
            self.restore_faults.borrow_mut().insert(name.into(), fault);
        }

        fn fault(
            &self,
            faults: &RefCell<HashMap<String, Fault>>,
            target: &Path,
        ) -> std::io::Result<()> {
            let name = target
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let mut faults = faults.borrow_mut();
            match faults.get_mut(&name) {
                Some(Fault::Broken) => Err(std::io::Error::other("simulated failure")),
                Some(Fault::Locked(left)) if *left > 0 => {
                    *left -= 1;
                    Err(std::io::Error::from_raw_os_error(
                        windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32,
                    ))
                }
                _ => Ok(()),
            }
        }
    }

    impl Host for FakeHost {
        fn exe_version(&self, _: &Path) -> Option<(u16, u16, u16, u16)> {
            self.version
        }
        fn wait_for_exit(&self, _: u32, _: u64, _: u32) -> ProcessWait {
            self.wait
        }
        fn replace(&self, source: &Path, target: &Path) -> std::io::Result<()> {
            let restoring = source.components().any(|c| c.as_os_str() == "backup");
            let faults = if restoring {
                &self.restore_faults
            } else {
                &self.install_faults
            };
            self.fault(faults, target)?;
            replace_file(source, target)
        }
        fn remove(&self, path: &Path) -> std::io::Result<()> {
            self.fault(&self.restore_faults, path)?;
            fs::remove_file(path)
        }
        fn restart(&self, _: &UpdateJob) -> std::io::Result<()> {
            self.restarts.set(self.restarts.get() + 1);
            if self.restart_fails {
                Err(std::io::Error::other("no such file"))
            } else {
                Ok(())
            }
        }
        fn exe_dir(&self) -> Result<PathBuf, String> {
            Ok(self.exe_dir.clone())
        }
        fn report(&self, text: &str) {
            self.reports.borrow_mut().push(text.into());
        }
        fn pause(&self, _: Duration) {
            self.pauses.set(self.pauses.get() + 1);
        }
    }

    /// Canned HTTP responses by URL, with a request log.
    #[derive(Default)]
    pub struct FakeHttp {
        pub responses: HashMap<String, Result<(u16, Vec<u8>), bool>>,
        pub requests: RefCell<Vec<String>>,
    }

    impl FakeHttp {
        pub fn serve(&mut self, url: &str, status: u16, body: impl Into<Vec<u8>>) {
            self.responses.insert(url.into(), Ok((status, body.into())));
        }
        /// `timed_out` selects a timeout over another connection failure.
        pub fn fail(&mut self, url: &str, timed_out: bool) {
            self.responses.insert(url.into(), Err(timed_out));
        }
    }

    impl Http for FakeHttp {
        fn get(&self, url: &str, _: &[(&str, &str)]) -> Result<HttpResponse, HttpFailure> {
            self.requests.borrow_mut().push(url.into());
            match self.responses.get(url) {
                Some(Ok((status, body))) => Ok(HttpResponse {
                    status: *status,
                    body: Box::new(std::io::Cursor::new(body.clone())),
                }),
                Some(Err(true)) => Err(HttpFailure::TimedOut),
                Some(Err(false)) => Err(HttpFailure::Failed("connection refused".into())),
                None => Ok(HttpResponse {
                    status: 404,
                    body: Box::new(std::io::empty()),
                }),
            }
        }
    }
}

#[cfg(test)]
mod install_tests {
    use super::fakes::{FakeHost, Fault};
    use super::*;

    struct Fixture {
        root: PathBuf,
        stage: PathBuf,
        target: PathBuf,
        backup: PathBuf,
        host: FakeHost,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// A staged package (in `work/package`) and an existing installation.
    fn fixture() -> Fixture {
        let root = std::env::temp_dir().join(format!("emm-install-{}", util::new_id()));
        let work = root.join("work");
        let (stage, target) = (work.join("package"), root.join("app"));
        fs::create_dir_all(stage.join("docs")).unwrap();
        fs::create_dir_all(target.join("data")).unwrap();
        fs::write(stage.join(EXE_NAME), "new exe").unwrap();
        fs::write(stage.join("docs/README.md"), "new readme").unwrap();
        fs::write(target.join(EXE_NAME), "old exe").unwrap();
        fs::write(target.join("data/presets.json"), "personal").unwrap();
        let mut files = BTreeMap::new();
        for name in [EXE_NAME, "docs/README.md"] {
            files.insert(name.to_string(), hash_file(&stage.join(name)).unwrap());
        }
        let manifest = UpdateManifest {
            version: current_version().to_string(),
            files,
        };
        fs::write(
            stage.join(MANIFEST_NAME),
            serde_json::to_string(&manifest).unwrap(),
        )
        .unwrap();
        let mut host = FakeHost::new(current_version());
        host.exe_dir = stage.clone();
        Fixture {
            backup: work.join("backup"),
            root,
            stage,
            target,
            host,
        }
    }

    impl Fixture {
        fn install(&self) -> Result<(), UpdateError> {
            install(
                &self.stage,
                &self.target,
                &self.backup,
                current_version(),
                &self.host,
            )
        }
        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.target.join(name)).unwrap_or_default()
        }
    }

    #[test]
    fn installs_and_preserves_data() {
        let f = fixture();
        f.install().unwrap();
        assert_eq!(f.read(EXE_NAME), "new exe");
        assert_eq!(f.read("docs/README.md"), "new readme");
        assert_eq!(f.read("data/presets.json"), "personal");
        assert_eq!(
            fs::read_to_string(f.backup.join(EXE_NAME)).unwrap(),
            "old exe"
        );
    }

    #[test]
    fn rolls_back_on_failure() {
        let f = fixture();
        f.host.fail_install("README.md", Fault::Broken);
        let error = f.install().unwrap_err().to_string();
        assert!(
            error.contains("previous application files were restored"),
            "{error}"
        );
        assert_eq!(f.read(EXE_NAME), "old exe");
        assert!(!f.target.join("docs/README.md").exists());
        assert_eq!(f.read("data/presets.json"), "personal");
    }

    #[test]
    fn transient_locks_are_retried() {
        let f = fixture();
        f.host.fail_install(EXE_NAME, Fault::Locked(3));
        f.install().unwrap();
        assert_eq!(f.read(EXE_NAME), "new exe");
        assert_eq!(f.host.pauses.get(), 3);
    }

    #[test]
    fn a_lock_that_never_clears_is_bounded_and_rolled_back() {
        let f = fixture();
        f.host.fail_install("README.md", Fault::Locked(u32::MAX));
        assert!(f.install().is_err());
        assert_eq!(f.host.pauses.get(), RETRY_ATTEMPTS - 1);
        assert_eq!(f.read(EXE_NAME), "old exe");
    }

    #[test]
    fn failed_restores_keep_the_backup() {
        let f = fixture();
        f.host.fail_install("README.md", Fault::Broken);
        f.host.fail_restore(EXE_NAME, Fault::Broken);
        let error = f.install().unwrap_err().to_string();
        assert!(error.contains("could not be restored"), "{error}");
        assert!(error.contains(&f.backup.display().to_string()));
        assert_eq!(
            fs::read_to_string(f.backup.join(EXE_NAME)).unwrap(),
            "old exe",
            "the backup survives for manual recovery"
        );
    }

    #[test]
    fn rejects_tampered_files_and_wrong_versions() {
        let f = fixture();
        fs::write(f.stage.join("docs/README.md"), "tampered").unwrap();
        assert!(validate(&f.stage, current_version(), &f.host).is_err());
        fs::write(f.stage.join("docs/README.md"), "new readme").unwrap();
        assert!(validate(&f.stage, current_version(), &f.host).is_ok());
        let mut other = FakeHost::new(Version(9, 9, 9));
        other.exe_dir = f.stage.clone();
        let error = validate(&f.stage, current_version(), &other).unwrap_err();
        assert!(error.to_string().contains("executable version"));
        fs::write(f.stage.join("extra.dll"), "unlisted").unwrap();
        assert!(validate(&f.stage, current_version(), &f.host).is_err());
        assert_eq!(
            f.read(EXE_NAME),
            "old exe",
            "checks never touch the installation"
        );
    }

    /// Write the job the running app hands to the staged helper.
    fn job(f: &Fixture) -> PathBuf {
        let work = f.stage.parent().unwrap();
        let prepared = PreparedUpdate {
            work: work.to_path_buf(),
            stage: f.stage.clone(),
            version: current_version(),
        };
        let parent = ParentProcess { id: 42, started: 7 };
        let job = UpdateJob::new(&prepared, &f.target, None, parent).unwrap();
        let path = work.join("job.json");
        fs::write(&path, serde_json::to_string(&job).unwrap()).unwrap();
        path
    }

    #[test]
    fn helper_installs_and_restarts() {
        let f = fixture();
        let path = job(&f);
        assert_eq!(run_installer_with(&path.to_string_lossy(), &f.host), 0);
        assert_eq!(f.read(EXE_NAME), "new exe");
        assert_eq!(f.host.restarts.get(), 1);
        assert!(f.host.reports.borrow().is_empty());
    }

    #[test]
    fn helper_waits_for_the_app_to_close() {
        let mut f = fixture();
        f.host.wait = ProcessWait::Timeout;
        let path = job(&f);
        assert_eq!(run_installer_with(&path.to_string_lossy(), &f.host), 1);
        let report = f.host.reports.borrow()[0].clone();
        assert!(report.contains("still running"), "{report}");
        assert_eq!(f.read(EXE_NAME), "old exe");
        assert_eq!(f.host.restarts.get(), 0);
    }

    #[test]
    fn restart_failure_reports_the_installed_version() {
        let mut f = fixture();
        f.host.restart_fails = true;
        let path = job(&f);
        assert_eq!(run_installer_with(&path.to_string_lossy(), &f.host), 1);
        let report = f.host.reports.borrow()[0].clone();
        assert!(report.starts_with("The update was installed."), "{report}");
        assert!(report.contains("Open "), "{report}");
        assert_eq!(
            f.read(EXE_NAME),
            "new exe",
            "the new version stays installed"
        );
        let work = f.stage.parent().unwrap();
        assert!(work.join("update-error.txt").is_file());
    }

    #[test]
    fn helper_refuses_an_unexpected_location() {
        let mut f = fixture();
        f.host.exe_dir = f.root.clone();
        let path = job(&f);
        assert_eq!(run_installer_with(&path.to_string_lossy(), &f.host), 1);
        assert!(f.host.reports.borrow()[0].contains("unexpected location"));
        assert_eq!(f.read(EXE_NAME), "old exe");
    }

    #[test]
    fn cleanup_only_removes_update_folders() {
        let temp = std::env::temp_dir();
        let ours = temp.join(format!("EmpireModManager-update-{}", util::new_id()));
        let upper = temp.join(format!(
            "EmpireModManager-update-{}",
            util::new_id().to_uppercase()
        ));
        let other = temp.join(format!("emm-other-{}", util::new_id()));
        let nested = other.join(format!("EmpireModManager-update-{}", util::new_id()));
        for dir in [&ours, &upper, &nested] {
            fs::create_dir_all(dir).unwrap();
        }
        for dir in [&ours, &upper, &nested] {
            delete_work(dir);
        }
        assert!(!ours.exists());
        assert!(
            upper.exists(),
            "names this app never creates are left alone"
        );
        assert!(nested.exists(), "only folders directly in the temp folder");
        let _ = fs::remove_dir_all(upper);
        let _ = fs::remove_dir_all(other);
    }
}

#[cfg(test)]
mod package_tests {
    /// Run with `EMM_TEST_ZIP=<path to release zip> cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn extracts_real_release_package() {
        let zip = std::path::PathBuf::from(std::env::var("EMM_TEST_ZIP").expect("EMM_TEST_ZIP"));
        let stage = std::env::temp_dir().join(format!("emm-pkg-{}", crate::util::new_id()));
        // The real host reads the packaged executable's version resource.
        super::extract_with(
            &zip,
            &stage,
            super::current_version(),
            super::ARCHIVE_LIMITS,
            &super::SystemHost,
        )
        .expect("package validates");
        let _ = std::fs::remove_dir_all(stage);
    }
}

#[cfg(test)]
mod archive_tests {
    use super::fakes::{FakeHost, FakeHttp};
    use super::*;
    use zip::write::SimpleFileOptions;

    struct Fixture {
        root: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// A package like `package-release.ps1` produces.
    fn package(
        entries: &[(&str, Vec<u8>)],
        manifest: Option<&BTreeMap<String, String>>,
    ) -> (Fixture, PathBuf) {
        let root = std::env::temp_dir().join(format!("emm-zip-{}", util::new_id()));
        fs::create_dir_all(&root).unwrap();
        let version = current_version();
        let prefix = format!("EmpireModManager-{version}-win-x64/");
        let mut files: Vec<(String, Vec<u8>)> = entries
            .iter()
            .map(|(n, d)| (n.to_string(), d.clone()))
            .collect();
        let mut hashes = BTreeMap::new();
        for (name, data) in &files {
            hashes.insert(name.clone(), hex(&Sha256::digest(data)));
        }
        let manifest = UpdateManifest {
            version: version.to_string(),
            files: manifest.cloned().unwrap_or(hashes),
        };
        files.push((MANIFEST_NAME.into(), serde_json::to_vec(&manifest).unwrap()));
        let path = root.join("package.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zip.add_directory(prefix.clone(), options).unwrap();
        for (name, data) in &files {
            zip.start_file(format!("{prefix}{name}"), options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        (Fixture { root }, path)
    }

    fn exe() -> Vec<u8> {
        b"MZ application".to_vec()
    }

    fn valid() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            (EXE_NAME, exe()),
            ("README.md", b"readme".to_vec()),
            ("docs/notes.txt", b"notes".to_vec()),
        ]
    }

    fn host() -> FakeHost {
        FakeHost::new(current_version())
    }

    fn extract(zip: &Path, stage: &Path) -> Result<(), UpdateError> {
        extract_with(zip, stage, current_version(), ARCHIVE_LIMITS, &host())
    }

    #[test]
    fn extracts_normal_package() {
        let (fixture, zip) = package(&valid(), None);
        let stage = fixture.root.join("stage");
        extract(&zip, &stage).unwrap();
        assert_eq!(fs::read(stage.join("docs/notes.txt")).unwrap(), b"notes");
        assert!(stage.join(EXE_NAME).is_file());
    }

    #[test]
    fn small_budgets_reject_and_clean_up() {
        let (fixture, zip) = package(&valid(), None);
        let stage = fixture.root.join("stage");
        let tight = ArchiveLimits {
            max_entries: 4000,
            max_total: 16,
        };
        assert!(matches!(
            extract_with(&zip, &stage, current_version(), tight, &host()),
            Err(UpdateError::InvalidRelease(_))
        ));
        assert!(!stage.exists(), "failed staging is removed");
        let few = ArchiveLimits {
            max_entries: 2,
            max_total: u64::MAX,
        };
        assert!(extract_with(&zip, &stage, current_version(), few, &host()).is_err());
        assert!(!stage.exists());
    }

    #[test]
    fn invalid_paths_are_rejected() {
        for bad in [
            "data/presets.json",
            "../escape.txt",
            "con.txt",
            "a/CON .log",
        ] {
            let mut entries = valid();
            entries.push((bad, b"x".to_vec()));
            let (fixture, zip) = package(&entries, None);
            let stage = fixture.root.join("stage");
            assert!(extract(&zip, &stage).is_err(), "{bad} should be rejected");
            assert!(!stage.exists());
        }
    }

    #[test]
    fn manifest_mismatches_are_rejected() {
        let mut wrong = BTreeMap::new();
        wrong.insert(EXE_NAME.to_string(), hex(&Sha256::digest(exe())));
        wrong.insert("README.md".to_string(), "0".repeat(64));
        wrong.insert("docs/notes.txt".to_string(), hex(&Sha256::digest(b"notes")));
        let (fixture, zip) = package(&valid(), Some(&wrong));
        let stage = fixture.root.join("stage");
        assert!(extract(&zip, &stage).is_err());
        assert!(!stage.exists());
        let mut unlisted = BTreeMap::new();
        unlisted.insert(EXE_NAME.to_string(), hex(&Sha256::digest(exe())));
        let (fixture, zip) = package(&valid(), Some(&unlisted));
        assert!(extract(&zip, &fixture.root.join("stage")).is_err());
    }

    #[test]
    fn containment_is_component_aware() {
        assert!(is_within(Path::new("C:\\"), Path::new("C:\\app\\x.exe")));
        assert!(is_within(Path::new("C:\\App"), Path::new("c:\\app\\x.exe")));
        assert!(!is_within(
            Path::new("C:\\app"),
            Path::new("C:\\apple\\x.exe")
        ));
        assert!(!is_within(Path::new("C:\\app"), Path::new("C:\\app")));
        assert!(!is_within(Path::new("C:\\app"), Path::new("D:\\app\\x")));
        assert!(is_within(
            Path::new(r"\\server\share\app"),
            Path::new(r"\\SERVER\share\app\x.exe")
        ));
        assert!(!is_within(
            Path::new(r"\\server\share\app"),
            Path::new(r"\\server\other\app\x.exe")
        ));
    }

    #[test]
    fn device_names_are_reserved() {
        for name in [
            "CON", "con.txt", "CON .txt", "nul.", "Com1.log", "LPT9", "lpt¹.x", "CONOUT$",
        ] {
            assert!(reserved_device_name(name), "{name}");
        }
        for name in ["console.txt", "COM10", "LPT0", "aux1", "readme.md"] {
            assert!(!reserved_device_name(name), "{name}");
        }
    }

    const ARCHIVE_URL: &str = "https://example.test/package.zip";
    const CHECKSUM_URL: &str = "https://example.test/package.zip.sha256";

    /// A release serving a real package, verified by `digest`, a checksum file
    /// holding `file_hash`, or both.
    fn served(
        digest: Option<String>,
        file_hash: Option<String>,
    ) -> (Fixture, FakeHttp, UpdateRelease) {
        let (fixture, zip) = package(&valid(), None);
        let bytes = fs::read(&zip).unwrap();
        let mut http = FakeHttp::default();
        http.serve(ARCHIVE_URL, 200, bytes.clone());
        let version = current_version();
        if let Some(hash) = &file_hash {
            http.serve(
                CHECKSUM_URL,
                200,
                format!("{hash}  {}\n", archive_name(version)),
            );
        }
        let release = UpdateRelease {
            version,
            tag: format!("v{version}"),
            notes: String::new(),
            page: String::new(),
            archive: ARCHIVE_URL.into(),
            checksum: file_hash.map(|_| CHECKSUM_URL.into()),
            size: bytes.len() as u64,
            archive_hash: digest,
        };
        (fixture, http, release)
    }

    fn real_hash(fixture: &Fixture) -> String {
        hash_file(&fixture.root.join("package.zip")).unwrap()
    }

    fn prepare(http: &FakeHttp, release: &UpdateRelease) -> Result<PreparedUpdate, UpdateError> {
        download_with(http, &host(), release, &|_| {}, &AtomicBool::new(false))
    }

    #[test]
    fn prepares_with_a_digest_a_checksum_file_or_both() {
        for (use_digest, use_file) in [(true, false), (false, true), (true, true)] {
            let (fixture, _, _) = served(None, None);
            let hash = real_hash(&fixture);
            let (_fixture, http, release) = served(
                use_digest.then(|| hash.to_uppercase()),
                use_file.then(|| hash.clone()),
            );
            let prepared = prepare(&http, &release).unwrap();
            assert!(prepared.stage.join(EXE_NAME).is_file());
            assert_eq!(prepared.version, current_version());
            assert_eq!(
                http.requests.borrow().len(),
                1 + usize::from(use_file),
                "{use_digest} {use_file}"
            );
            delete_work(&prepared.work);
            assert!(
                !prepared.work.exists(),
                "guarded cleanup removes the work folder"
            );
        }
    }

    #[test]
    fn disagreeing_checksums_fail_before_download() {
        let (fixture, _, _) = served(None, None);
        let hash = real_hash(&fixture);
        let (_fixture, http, release) = served(Some("0".repeat(64)), Some(hash));
        let error = prepare(&http, &release).unwrap_err();
        assert!(matches!(error, UpdateError::InvalidRelease(_)));
        assert!(error.to_string().contains("does not match"), "{error}");
        assert_eq!(
            http.requests.borrow().as_slice(),
            [CHECKSUM_URL],
            "ZIP never fetched"
        );
    }

    #[test]
    fn a_wrong_hash_or_short_download_is_rejected() {
        let (_fixture, http, release) = served(Some("0".repeat(64)), None);
        let error = prepare(&http, &release).unwrap_err().to_string();
        assert!(error.contains("failed SHA-256 verification"), "{error}");
        let (fixture, http, mut release) = served(None, None);
        release.archive_hash = Some(real_hash(&fixture));
        release.size += 10;
        let error = prepare(&http, &release).unwrap_err().to_string();
        assert!(error.contains("incomplete"), "{error}");
        release.size -= 20;
        let error = prepare(&http, &release).unwrap_err().to_string();
        assert!(error.contains("exceeds"), "{error}");
    }

    #[test]
    fn cancellation_and_http_failures_stop_preparation() {
        let (fixture, mut http, release) = served(None, None);
        let release = UpdateRelease {
            archive_hash: Some(real_hash(&fixture)),
            ..release
        };
        let cancelled = download_with(&http, &host(), &release, &|_| {}, &AtomicBool::new(true));
        assert!(matches!(cancelled, Err(UpdateError::Cancelled)));
        http.serve(ARCHIVE_URL, 503, Vec::new());
        let error = prepare(&http, &release).unwrap_err().to_string();
        assert_eq!(error, "Download failed with HTTP 503.");
        http.fail(ARCHIVE_URL, true);
        assert!(
            prepare(&http, &release)
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
    }

    #[test]
    fn release_checks_map_github_responses() {
        let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
        let mut http = FakeHttp::default();
        let current = Version(2, 0, 0);
        assert!(
            check_with(&http, current).unwrap().is_none(),
            "no releases yet"
        );
        http.serve(&url, 429, Vec::new());
        assert!(
            check_with(&http, current)
                .unwrap_err()
                .to_string()
                .contains("limiting")
        );
        http.serve(&url, 500, Vec::new());
        assert_eq!(
            check_with(&http, current).unwrap_err().to_string(),
            "GitHub returned HTTP 500."
        );
        http.fail(&url, true);
        assert!(
            check_with(&http, current)
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
        http.fail(&url, false);
        assert_eq!(
            check_with(&http, current).unwrap_err().to_string(),
            "connection refused"
        );
        let name = archive_name(Version(2, 1, 0));
        let base = format!("{REPOSITORY_URL}/releases/download/v2.1.0");
        http.serve(
            &url,
            200,
            format!(
                r#"{{"draft":false,"prerelease":false,"tag_name":"v2.1.0","body":"","assets":[{{"name":"{name}","state":"uploaded","size":10,"browser_download_url":"{base}/{name}","digest":"sha256:{}"}}]}}"#,
                "c".repeat(64)
            ),
        );
        let release = check_with(&http, current).unwrap().unwrap();
        assert_eq!(release.version, Version(2, 1, 0));
    }
}

#[cfg(test)]
mod job_tests {
    use super::*;

    fn prepared(root: &Path) -> PreparedUpdate {
        PreparedUpdate {
            work: root.join("work"),
            stage: root.join("work").join("package"),
            version: Version(9, 9, 9),
        }
    }

    const PARENT: ParentProcess = ParentProcess {
        id: 42,
        started: 1234,
    };

    #[test]
    fn job_targets_the_installation_with_default_data() {
        let root = std::env::temp_dir().join("emm-job");
        let install = root.join("Portable App");
        let job = UpdateJob::new(&prepared(&root), &install, None, PARENT).unwrap();
        assert!(same_path(Path::new(&job.target), &install));
        assert_eq!(job.data_home, None);
        let restart = job.restart_command();
        assert!(
            restart.get_envs().next().is_none(),
            "no data override added"
        );
        assert_eq!(
            restart.get_current_dir().map(Path::to_path_buf),
            Some(PathBuf::from(&job.target))
        );
    }

    #[test]
    fn job_carries_an_absolute_data_override() {
        let root = std::env::temp_dir().join("emm-job");
        let install = root.join("app");
        let data = util::resolve_home(
            Some(std::ffi::OsStr::new("relative-data")),
            Some(&root.join("caller")),
            Some(&install),
        );
        assert!(same_path(&data, &root.join("caller").join("relative-data")));
        let job = UpdateJob::new(&prepared(&root), &install, Some(&data), PARENT).unwrap();
        assert!(
            same_path(Path::new(&job.target), &install),
            "never the data folder"
        );
        let home = job.data_home.clone().unwrap();
        assert!(Path::new(&home).is_absolute());
        for command in [
            job.helper_command(Path::new("job.json")),
            job.restart_command(),
        ] {
            let envs: Vec<_> = command.get_envs().collect();
            assert_eq!(
                envs,
                [(
                    std::ffi::OsStr::new(util::HOME_VARIABLE),
                    Some(std::ffi::OsStr::new(&home))
                )]
            );
        }
        // The caller's own environment is never modified.
        assert_eq!(
            std::env::var_os(util::HOME_VARIABLE).is_some(),
            util::home_override().is_some()
        );
        let saved = serde_json::to_string(&job).unwrap();
        assert_eq!(serde_json::from_str::<UpdateJob>(&saved).unwrap(), job);
    }

    #[test]
    fn job_requires_a_valid_parent() {
        let root = std::env::temp_dir().join("emm-job");
        for parent in [
            ParentProcess { id: 42, started: 0 },
            ParentProcess { id: 0, started: 5 },
        ] {
            assert!(UpdateJob::new(&prepared(&root), &root, None, parent).is_err());
        }
        // Jobs written by 2.0.0 have no data location and still load.
        let legacy = r#"{"Stage":"s","Target":"t","Work":"w","Version":"2.0.0","ParentId":1,"ParentStarted":2}"#;
        assert_eq!(
            serde_json::from_str::<UpdateJob>(legacy).unwrap().data_home,
            None
        );
    }

    #[test]
    fn install_leaves_external_data_alone() {
        // With the data override, data lives outside the installation and stays untouched.
        let root = std::env::temp_dir().join(format!("emm-ext-{}", util::new_id()));
        let data = root.join("elsewhere").join("data");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("presets.json"), "personal").unwrap();
        let (stage, target) = (root.join("stage"), root.join("app"));
        fs::create_dir_all(&stage).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(stage.join(EXE_NAME), "new").unwrap();
        fs::write(target.join(EXE_NAME), "old").unwrap();
        let mut files = BTreeMap::new();
        files.insert(
            EXE_NAME.to_string(),
            hash_file(&stage.join(EXE_NAME)).unwrap(),
        );
        let manifest = UpdateManifest {
            version: current_version().to_string(),
            files,
        };
        fs::write(
            stage.join(MANIFEST_NAME),
            serde_json::to_string(&manifest).unwrap(),
        )
        .unwrap();
        let host = super::fakes::FakeHost::new(current_version());
        install(
            &stage,
            &target,
            &root.join("backup"),
            current_version(),
            &host,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(data.join("presets.json")).unwrap(),
            "personal"
        );
        assert!(!target.join("data").exists());
        let _ = fs::remove_dir_all(root);
    }
}
