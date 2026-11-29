//! Path, JSON and identifier helpers shared by the whole application.

use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

static BASE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Folder that contains the executable. Settings live in `data` beside it so the
/// application stays portable.
pub fn base_dir() -> &'static Path {
    BASE_DIR.get_or_init(|| {
        if let Some(home) = std::env::var_os("EMPIRE_MOD_MANAGER_HOME") {
            return PathBuf::from(home);
        }
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."))
    })
}

pub fn data_path(name: &str) -> PathBuf {
    base_dir().join("data").join(name)
}

/// Equivalent of .NET `Path.GetFullPath`: absolute, normalised, without a trailing
/// separator (except for drive roots).
pub fn full_path(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() {
        return String::new();
    }
    let absolute = std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path));
    let mut normal = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                normal.pop();
            }
            Component::CurDir => {}
            other => normal.push(other.as_os_str()),
        }
    }
    let mut text = normal.to_string_lossy().replace('/', "\\");
    while text.len() > 3 && text.ends_with('\\') {
        text.pop();
    }
    text
}

/// Case-insensitive identity for a path (Windows file systems ignore case).
pub fn path_key(path: &str) -> String {
    full_path(path).to_lowercase()
}

pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

pub fn cmp_ignore_case(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_uppercase().cmp(&b.to_uppercase())
}

pub fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// Equivalent of .NET `Path.GetRelativePath`: returns `target` relative to `base`,
/// or the absolute target when they are on different roots.
pub fn relative_path(base: &str, target: &str) -> String {
    let base = full_path(base);
    let target = full_path(target);
    let base_parts: Vec<String> = Path::new(&base)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    let target_parts: Vec<String> = Path::new(&target)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    if base_parts.is_empty()
        || target_parts.is_empty()
        || !eq_ignore_case(&base_parts[0], &target_parts[0])
    {
        return target;
    }
    let common = base_parts
        .iter()
        .zip(&target_parts)
        .take_while(|(a, b)| eq_ignore_case(a, b))
        .count();
    let mut parts: Vec<String> = Vec::new();
    for _ in common..base_parts.len() {
        parts.push("..".into());
    }
    parts.extend(target_parts[common..].iter().cloned());
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("\\")
    }
}

/// Serialise indented JSON through a temporary file, keeping the previous save as
/// `<file>.bak`, so a failed write never destroys existing settings.
pub fn write_json<T: Serialize + ?Sized>(value: &T, path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    fs::write(&temporary, text)?;
    if path.exists() {
        let mut backup = path.as_os_str().to_owned();
        backup.push(".bak");
        fs::copy(path, PathBuf::from(backup))?;
    }
    fs::rename(&temporary, path)
}

/// Read a JSON file, removing a UTF-8 byte-order mark first (PowerShell and .NET may write one).
pub fn read_text(path: &Path) -> io::Result<String> {
    let text = fs::read_to_string(path)?;
    Ok(text
        .strip_prefix('\u{feff}')
        .map(str::to_string)
        .unwrap_or(text))
}

/// 32 lowercase hex characters, like .NET `Guid.ToString("N")`.
pub fn new_id() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut out = String::with_capacity(32);
    for salt in 0..2u64 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        hasher.write_u64(salt);
        hasher.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default(),
        );
        hasher.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", hasher.finish()));
    }
    out
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn is_hex64(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Remove `//` and `/* */` comments and trailing commas so lenient `modinfo.json`
/// files (as accepted by the original .NET parser) can be read by serde_json.
pub fn lenient_json(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut in_string = false;
    while i < chars.len() {
        let c = chars[i];
        if in_string {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
                i += 1;
            }
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                i += 2;
                while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                    i += 1;
                }
                i += 2;
            }
            ',' => {
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                if !matches!(chars.get(j), Some('}') | Some(']')) {
                    out.push(c);
                }
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths() {
        assert_eq!(
            relative_path(r"C:\Game\corruption", r"C:\Game\corruption\Mods\My Mod"),
            r"Mods\My Mod"
        );
        assert_eq!(
            relative_path(r"C:\Game\corruption", r"C:\Game\GameData\Mods\X"),
            r"..\GameData\Mods\X"
        );
        assert_eq!(
            relative_path(r"C:\Game\corruption", r"D:\Mods\X"),
            r"D:\Mods\X"
        );
        assert_eq!(
            relative_path(r"c:\game\CORRUPTION", r"C:\Game\corruption\mods\x"),
            r"mods\x"
        );
    }

    #[test]
    fn lenient_json_is_parsed() {
        let text = "{ // comment\n \"name\": \"a // not comment\", /* block */ \"list\": [1,2,], }";
        let value: serde_json::Value = serde_json::from_str(&lenient_json(text)).unwrap();
        assert_eq!(value["name"], "a // not comment");
        assert_eq!(value["list"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn ids_are_unique_hex() {
        let a = new_id();
        let b = new_id();
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
