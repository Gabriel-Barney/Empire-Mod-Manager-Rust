//! Verified self-update from this project's GitHub releases.
//!
//! Flow: check the latest stable release → download the Windows ZIP → verify
//! SHA-256 (checksum file and/or GitHub digest) → extract into a temporary
//! folder → verify every file against `update-manifest.json` → start the new
//! executable with `--apply-update`, which waits for this process to exit,
//! backs up and replaces application files (never `data/`), rolls back on
//! failure and restarts the app.

use crate::util::{self, hex, is_hex64};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const REPOSITORY: &str = "Gabriel-Barney/Empire-Mod-Manager-Rust";
pub const REPOSITORY_URL: &str = "https://github.com/Gabriel-Barney/Empire-Mod-Manager-Rust";
pub const MANIFEST_NAME: &str = "update-manifest.json";
pub const EXE_NAME: &str = "EmpireModManager.exe";
const MAX_ARCHIVE: u64 = 300 * 1024 * 1024;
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

pub fn parse_version(text: &str) -> Result<Version, String> {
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

pub fn archive_name(version: Version) -> String {
    format!("EmpireModManager-{version}-win-x64.zip")
}

/// Problems with the published release itself (as opposed to network errors).
#[derive(Debug)]
pub enum UpdateError {
    InvalidRelease(String),
    Other(String),
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::InvalidRelease(m) | UpdateError::Other(m) => f.write_str(m),
        }
    }
}

fn invalid(message: impl Into<String>) -> UpdateError {
    UpdateError::InvalidRelease(message.into())
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .user_agent(format!("EmpireModManager/{}", current_version()))
        .build()
        .into()
}

pub fn check() -> Result<Option<UpdateRelease>, UpdateError> {
    let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
    let mut response = agent(Duration::from_secs(15))
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(|e| {
            UpdateError::Other(match e {
                ureq::Error::Timeout(_) => "The update check timed out. Please try again.".into(),
                other => other.to_string(),
            })
        })?;
    match response.status().as_u16() {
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
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| UpdateError::Other(e.to_string()))?;
    parse_release(&body, current_version())
}

pub fn parse_release(json: &str, current: Version) -> Result<Option<UpdateRelease>, UpdateError> {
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

pub fn parse_checksum(text: &str, file_name: &str) -> Result<String, UpdateError> {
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
    mut progress: impl FnMut(u64),
) -> Result<u64, UpdateError> {
    let mut buffer = vec![0u8; 81920];
    let mut total = 0u64;
    loop {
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

pub fn download(
    release: &UpdateRelease,
    progress: &dyn Fn(String),
) -> Result<PreparedUpdate, UpdateError> {
    let work = std::env::temp_dir().join(format!("EmpireModManager-update-{}", util::new_id()));
    fs::create_dir_all(&work).map_err(|e| UpdateError::Other(e.to_string()))?;
    let result = (|| {
        let http = agent(Duration::from_secs(300));
        progress("Downloading and verifying the update…".into());
        let get = |url: &str| -> Result<ureq::http::Response<ureq::Body>, UpdateError> {
            let response = http
                .get(url)
                .call()
                .map_err(|e| UpdateError::Other(e.to_string()))?;
            if !response.status().is_success() {
                return Err(UpdateError::Other(format!(
                    "Download failed with HTTP {}.",
                    response.status().as_u16()
                )));
            }
            Ok(response)
        };
        let mut hash = release.archive_hash.clone();
        if let Some(url) = &release.checksum {
            let mut response = get(url)?;
            let mut buffer = Vec::new();
            read_limited(
                &mut response.body_mut().as_reader(),
                &mut buffer,
                4096,
                |_| {},
            )?;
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
        let zip_path = work.join(release.archive_name());
        {
            let mut response = get(&release.archive)?;
            let mut file =
                fs::File::create(&zip_path).map_err(|e| UpdateError::Other(e.to_string()))?;
            let size = release.size;
            let received = read_limited(
                &mut response.body_mut().as_reader(),
                &mut file,
                size,
                |total| {
                    progress(format!("Downloading update… {}%", total * 100 / size));
                },
            )?;
            if received != size {
                return Err(invalid("The update download is incomplete."));
            }
        }
        if !hash_file(&zip_path)?.eq_ignore_ascii_case(&hash) {
            return Err(invalid(
                "The update failed SHA-256 verification. Your current installation has not been changed.",
            ));
        }
        progress("Preparing the new version…".into());
        let stage = work.join("package");
        extract(&zip_path, &stage, release.version)?;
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

pub fn hash_file(path: &Path) -> Result<String, UpdateError> {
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
        .is_some_and(|p| util::eq_ignore_case(&p.to_string_lossy(), &temp));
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

/// Resolve a manifest-relative path inside `root`, rejecting traversal, device
/// names, the personal `data` folder and links.
pub fn safe_path(root: &Path, relative: &str) -> Result<PathBuf, UpdateError> {
    if relative.trim().is_empty() || relative.contains(':') || relative.contains('\\') {
        return Err(invalid("Unsafe update file path."));
    }
    let parts: Vec<&str> = relative.split('/').collect();
    let reserved = |p: &str| {
        let stem = p.split('.').next().unwrap_or("").to_ascii_uppercase();
        matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit())
    };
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
    let root_full = util::full_path(&root.to_string_lossy());
    let full_text = util::full_path(&full.to_string_lossy());
    if !full_text
        .to_lowercase()
        .starts_with(&format!("{}\\", root_full.to_lowercase()))
    {
        return Err(invalid(
            "The update contains a file outside the application folder.",
        ));
    }
    // Reject links anywhere between the file and the root.
    let mut current = PathBuf::from(&full_text);
    loop {
        if let Ok(metadata) = fs::symlink_metadata(&current)
            && crate::platform::is_reparse_point(&metadata)
        {
            return Err(invalid(
                "The update cannot use symbolic links or junctions.",
            ));
        }
        if util::eq_ignore_case(&current.to_string_lossy(), &root_full) {
            break;
        }
        if !current.pop() {
            return Err(invalid("Invalid update folder."));
        }
    }
    Ok(PathBuf::from(full_text))
}

pub fn extract(archive: &Path, stage: &Path, expected: Version) -> Result<(), UpdateError> {
    let other = |e: &dyn std::fmt::Display| UpdateError::Other(e.to_string());
    let file = fs::File::open(archive).map_err(|e| other(&e))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| invalid(format!("The update ZIP is unreadable: {e}")))?;
    if zip.len() > 4000 {
        return Err(invalid("The update package is too large."));
    }
    let mut total = 0u64;
    for i in 0..zip.len() {
        total += zip
            .by_index_raw(i)
            .map_err(|e| invalid(e.to_string()))?
            .size();
    }
    if total > 1024 * 1024 * 1024 {
        return Err(invalid("The update package is too large."));
    }
    let prefix = format!("EmpireModManager-{expected}-win-x64/");
    let mut seen = HashSet::new();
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
        std::io::copy(&mut entry, &mut out).map_err(|e| other(&e))?;
    }
    validate(stage, expected)?;
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UpdateManifest {
    pub version: String,
    pub files: BTreeMap<String, String>,
}

fn list_files(root: &Path, dir: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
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

pub fn validate(stage: &Path, expected: Version) -> Result<UpdateManifest, UpdateError> {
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
    list_files(stage, stage, &mut actual).map_err(|e| UpdateError::Other(e.to_string()))?;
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
    let version = crate::platform::file_version(&stage.join(EXE_NAME));
    if !version.is_some_and(|(a, b, c, _)| {
        (a as u32, b as u32, c as u32) == (expected.0, expected.1, expected.2)
    }) {
        return Err(invalid(
            "The packaged executable version does not match the release.",
        ));
    }
    Ok(manifest)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UpdateJob {
    pub stage: String,
    pub target: String,
    pub work: String,
    pub version: String,
    pub parent_id: u32,
    pub parent_started: u64,
}

impl PreparedUpdate {
    /// Start the downloaded executable as the installer for this installation.
    pub fn start_installer(&self) -> Result<(), String> {
        let job = UpdateJob {
            stage: self.stage.to_string_lossy().into(),
            target: util::base_dir().to_string_lossy().into(),
            work: self.work.to_string_lossy().into(),
            version: self.version.to_string(),
            parent_id: std::process::id(),
            parent_started: crate::platform::current_process_start(),
        };
        let path = self.work.join("job.json");
        fs::write(
            &path,
            serde_json::to_string(&job).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        std::process::Command::new(self.stage.join(EXE_NAME))
            .arg("--apply-update")
            .arg(&path)
            .current_dir(&self.stage)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("The updater could not be started: {e}"))
    }
}

/// Entry point for `--apply-update <job.json>`, run from the staged new version.
pub fn run_installer(job_path: &str) -> i32 {
    let mut job: Option<UpdateJob> = None;
    let result = (|| -> Result<(), String> {
        let loaded: UpdateJob =
            serde_json::from_str(&util::read_text(Path::new(job_path)).map_err(|e| e.to_string())?)
                .map_err(|_| "The update job is missing.".to_string())?;
        let stage = util::full_path(&loaded.stage);
        let here = util::full_path(&util::base_dir().to_string_lossy());
        let stage_parent = Path::new(&stage)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let expected_job = Path::new(&loaded.work).join("job.json");
        if !util::eq_ignore_case(&stage, &here)
            || !util::eq_ignore_case(&stage_parent, &util::full_path(&loaded.work))
            || !util::eq_ignore_case(
                &util::full_path(job_path),
                &util::full_path(&expected_job.to_string_lossy()),
            )
        {
            return Err("The updater was started from an unexpected location.".into());
        }
        job = Some(loaded);
        let job = job.as_ref().unwrap();
        if !crate::platform::wait_for_process_exit(job.parent_id, job.parent_started, 90_000) {
            return Err(
                "The program is still running. Close it before trying the update again.".into(),
            );
        }
        let version = parse_version(&job.version)?;
        install(
            Path::new(&job.stage),
            Path::new(&job.target),
            &Path::new(&job.work).join("backup"),
            version,
            |_| Ok(()),
        )
        .map_err(|e| e.to_string())?;
        std::process::Command::new(Path::new(&job.target).join(EXE_NAME))
            .arg("--updated")
            .arg(&job.work)
            .current_dir(&job.target)
            .spawn()
            .map_err(|_| {
                "The updated app could not restart. Open EmpireModManager.exe manually.".to_string()
            })?;
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(message) => {
            let mut text = format!("The update could not be completed.\n\n{message}");
            if let Some(job) = &job {
                let _ = fs::write(Path::new(&job.work).join("update-error.txt"), &message);
                text.push_str(&format!(
                    "\n\nUpdate files and any backup are in:\n{}",
                    job.work
                ));
            }
            crate::platform::message_box("Empire Mod Manager update", &text, true);
            1
        }
    }
}

/// Replace application files in `target` with the verified `stage` copy,
/// backing up existing files first and restoring them if anything fails.
pub fn install(
    stage: &Path,
    target: &Path,
    backup: &Path,
    expected: Version,
    mut after_copy: impl FnMut(&str) -> Result<(), String>,
) -> Result<(), UpdateError> {
    let other = |e: &dyn std::fmt::Display| UpdateError::Other(e.to_string());
    let manifest = validate(stage, expected)?;
    let stage_full = util::full_path(&stage.to_string_lossy()).to_lowercase();
    let target_full = util::full_path(&target.to_string_lossy()).to_lowercase();
    if stage_full == target_full
        || target_full.starts_with(&format!("{stage_full}\\"))
        || stage_full.starts_with(&format!("{target_full}\\"))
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
            replace(
                &safe_path(stage, relative).map_err(|e| e.to_string())?,
                &safe_path(target, relative).map_err(|e| e.to_string())?,
            )?;
            changed.push(relative.clone());
            after_copy(relative)?;
        }
        Ok(())
    })();
    if let Err(failure) = failure {
        let mut rollback_errors = Vec::new();
        for relative in changed.iter().rev() {
            let restore = (|| -> Result<(), String> {
                let path = safe_path(target, relative).map_err(|e| e.to_string())?;
                if existing.contains(relative) {
                    replace(
                        &safe_path(backup, relative).map_err(|e| e.to_string())?,
                        &path,
                    )
                } else {
                    fs::remove_file(&path).map_err(|e| e.to_string())
                }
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

fn replace(source: &Path, target: &Path) -> Result<(), String> {
    let temporary = target.with_file_name(format!(
        "{}.update-{}",
        target
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        util::new_id()
    ));
    let result = fs::copy(source, &temporary)
        .and_then(|_| fs::rename(&temporary, target))
        .map_err(|e| e.to_string());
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
mod install_tests {
    use super::*;

    /// Build a staged package around a copy of the test binary (which carries
    /// this crate's version resource) and install it over a fake installation.
    fn fixture() -> (PathBuf, PathBuf, PathBuf, Version) {
        let root = std::env::temp_dir().join(format!("emm-install-{}", util::new_id()));
        let (stage, target) = (root.join("stage"), root.join("app"));
        fs::create_dir_all(stage.join("docs")).unwrap();
        fs::create_dir_all(target.join("data")).unwrap();
        fs::copy(std::env::current_exe().unwrap(), stage.join(EXE_NAME)).unwrap();
        fs::write(stage.join("docs/README.md"), "new readme").unwrap();
        fs::write(target.join(EXE_NAME), "old exe").unwrap();
        fs::write(target.join("data/presets.json"), "personal").unwrap();
        let mut files = BTreeMap::new();
        for name in [EXE_NAME, "docs/README.md"] {
            files.insert(name.to_string(), hash_file(&stage.join(name)).unwrap());
        }
        let version = current_version();
        let manifest = UpdateManifest {
            version: version.to_string(),
            files,
        };
        fs::write(
            stage.join(MANIFEST_NAME),
            serde_json::to_string(&manifest).unwrap(),
        )
        .unwrap();
        (root, stage, target, version)
    }

    #[test]
    fn installs_and_preserves_data() {
        let (root, stage, target, version) = fixture();
        install(&stage, &target, &root.join("backup"), version, |_| Ok(())).unwrap();
        assert_eq!(
            fs::read_to_string(target.join("docs/README.md")).unwrap(),
            "new readme"
        );
        assert_eq!(
            fs::read_to_string(target.join("data/presets.json")).unwrap(),
            "personal"
        );
        assert_eq!(
            fs::read_to_string(root.join("backup").join(EXE_NAME)).unwrap(),
            "old exe"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rolls_back_on_failure() {
        let (root, stage, target, version) = fixture();
        let result = install(&stage, &target, &root.join("backup"), version, |name| {
            if name == "docs/README.md" {
                Err("simulated failure".into())
            } else {
                Ok(())
            }
        });
        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(target.join(EXE_NAME)).unwrap(),
            "old exe"
        );
        assert!(!target.join("docs/README.md").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_tampered_files() {
        let (root, stage, _target, version) = fixture();
        fs::write(stage.join("docs/README.md"), "tampered").unwrap();
        assert!(validate(&stage, version).is_err());
        fs::write(stage.join("docs/README.md"), "new readme").unwrap();
        fs::write(stage.join("extra.dll"), "unlisted").unwrap();
        assert!(validate(&stage, version).is_err());
        let _ = fs::remove_dir_all(root);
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
        super::extract(&zip, &stage, super::current_version()).expect("package validates");
        let _ = std::fs::remove_dir_all(stage);
    }
}
