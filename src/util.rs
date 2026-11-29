//! Path, JSON and identifier helpers shared by the whole application.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

static BASE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Environment variable that relocates `data` and reports away from the executable.
pub const HOME_VARIABLE: &str = "EMPIRE_MOD_MANAGER_HOME";

/// Folder that contains the running executable.
pub fn exe_dir() -> Result<PathBuf, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("The program's location could not be determined: {e}"))?;
    exe.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .ok_or_else(|| "The program's folder could not be determined.".to_string())
}

/// Where `data` and reports live: the environment override (relative values are
/// resolved against `cwd`, the original working directory), else the executable's folder.
pub fn resolve_home(
    override_value: Option<&std::ffi::OsStr>,
    cwd: Option<&Path>,
    exe_dir: Option<&Path>,
) -> PathBuf {
    if let Some(home) = override_value.filter(|h| !h.is_empty()) {
        let home = Path::new(home);
        if home.is_absolute() {
            return home.to_path_buf();
        }
        if let Some(cwd) = cwd {
            return cwd.join(home);
        }
        return std::path::absolute(home).unwrap_or_else(|_| home.to_path_buf());
    }
    exe_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Folder that holds `data` and reports. Defaults to the executable's folder so the
/// application stays portable; resolved once, at startup, before any directory change.
pub fn base_dir() -> &'static Path {
    BASE_DIR.get_or_init(|| {
        let cwd = std::env::current_dir().ok();
        resolve_home(
            std::env::var_os(HOME_VARIABLE).as_deref(),
            cwd.as_deref(),
            exe_dir().ok().as_deref(),
        )
    })
}

/// The absolute data location when the environment override is active, so child
/// processes started from another directory keep using the same data.
pub fn home_override() -> Option<PathBuf> {
    std::env::var_os(HOME_VARIABLE)
        .filter(|h| !h.is_empty())
        .map(|_| base_dir().to_path_buf())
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

/// The identity of a mod folder, the same for every spelling Windows treats as
/// the same path: case, `/` or `\`, trailing separators, `.` and `..`, and
/// relative paths (resolved against the working directory). It never touches
/// the disk, so a mod that disappeared keeps its identity. The original path is
/// kept separately wherever it is shown or saved.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModKey(String);

impl ModKey {
    pub fn new(path: &str) -> Self {
        ModKey(path_key(path))
    }

    #[cfg(test)]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// Case-insensitive order by upper-case text. ASCII text is compared without
/// allocating; other text keeps the full Unicode case mapping.
pub fn cmp_ignore_case(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        return a
            .bytes()
            .map(|c| c.to_ascii_uppercase())
            .cmp(b.bytes().map(|c| c.to_ascii_uppercase()));
    }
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

/// Index of the first character at or after `i` that is neither whitespace nor
/// part of a comment.
fn skip_trivia(chars: &[char], mut i: usize) -> usize {
    loop {
        match (chars.get(i), chars.get(i + 1)) {
            (Some(c), _) if c.is_whitespace() => i += 1,
            (Some('/'), Some('/')) => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            (Some('/'), Some('*')) => {
                i += 2;
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
                i = (i + 2).min(chars.len());
            }
            _ => return i,
        }
    }
}

/// Remove `//` and `/* */` comments and trailing commas so lenient `modinfo.json`
/// files (as accepted by the original .NET parser) can be read by serde_json.
/// Quoted text and escapes are copied unchanged. Only metadata reading uses this;
/// every other JSON file is parsed strictly.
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
            '/' if matches!(chars.get(i + 1), Some('/') | Some('*')) => {
                // A comment separates tokens like whitespace does.
                i = skip_trivia(chars.as_slice(), i);
                out.push(' ');
            }
            ',' => {
                let next = skip_trivia(chars.as_slice(), i + 1);
                if !matches!(chars.get(next), Some('}') | Some(']')) {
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
    fn trailing_commas_before_comments_are_removed() {
        let cases = [
            "{ \"a\": 1, // last\n }",
            "{ \"a\": 1, /* last */ }",
            "{ \"a\": [1, /* x */ // y\n ], }",
            "{ \"a\": 1 /* unterminated",
        ];
        for text in &cases[..3] {
            let value: serde_json::Value = serde_json::from_str(&lenient_json(text))
                .unwrap_or_else(|e| panic!("{text:?}: {e}"));
            assert!(value["a"] == 1 || value["a"].as_array().is_some_and(|a| a.len() == 1));
        }
        assert!(serde_json::from_str::<serde_json::Value>(&lenient_json(cases[3])).is_err());
        // Comments never join tokens, and quoted text and escapes are untouched.
        assert!(serde_json::from_str::<serde_json::Value>(&lenient_json("[1/**/2]")).is_err());
        let quoted = r#"{ "a": "x, } /* y */ \" // z" }"#;
        let value: serde_json::Value = serde_json::from_str(&lenient_json(quoted)).unwrap();
        assert_eq!(value["a"], r#"x, } /* y */ " // z"#);
    }

    #[test]
    fn ascii_fast_paths_match_unicode_rules() {
        let words = [
            "alpha", "Alpha", "ALPHA", "beta", "_x", "[x", "a b", "", "Zed", "zed1", "Énergie",
            "énergie", "Straße",
        ];
        for a in words {
            for b in words {
                assert_eq!(
                    cmp_ignore_case(a, b),
                    a.to_uppercase().cmp(&b.to_uppercase()),
                    "{a:?} {b:?}"
                );
                assert_eq!(
                    eq_ignore_case(a, b),
                    a.to_lowercase() == b.to_lowercase(),
                    "{a:?} {b:?}"
                );
            }
        }
    }

    #[test]
    fn mod_keys_identify_windows_paths() {
        let same = |a: &str, b: &str| ModKey::new(a) == ModKey::new(b);
        assert!(same(r"C:\Games\Mod", r"c:\games\MOD"), "case");
        assert!(same(r"C:\Games\Mod", "C:/Games/Mod"), "separators");
        assert!(
            same(r"C:\Games\Mod", r"C:\Games\Mod\\"),
            "trailing separators"
        );
        assert!(
            same(r"C:\Games\Mod", r"C:\Games\.\Other\..\Mod"),
            "dot segments"
        );
        assert!(same(r"C:\", "c:/"), "drive roots keep their separator");
        assert_eq!(ModKey::new(r"C:\").as_str(), r"c:\");
        assert!(
            same(r"\\Server\Share\Mods\X\", r"\\server\share\mods\x"),
            "UNC"
        );
        let cwd = std::env::current_dir().unwrap();
        assert!(
            same(r"Mods\X", &cwd.join("Mods").join("X").to_string_lossy()),
            "relative"
        );
        assert!(!same(r"C:\Games\Mod", r"C:\Games\Mod2"), "distinct paths");
        assert!(!same(r"C:\a\b", r"D:\a\b"));
        assert!(!same(r"\\server\share\x", r"\\server\other\x"));
        let gone = r"C:\Definitely\Missing\Mod";
        assert_eq!(
            ModKey::new(gone).as_str(),
            gone.to_lowercase(),
            "no disk access"
        );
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

#[cfg(test)]
mod home_tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn home_resolution() {
        let exe = Path::new(r"C:\Apps\Empire");
        let cwd = Path::new(r"D:\Work");
        assert_eq!(resolve_home(None, Some(cwd), Some(exe)), exe);
        assert_eq!(
            resolve_home(Some(OsStr::new("")), Some(cwd), Some(exe)),
            exe
        );
        assert_eq!(
            resolve_home(Some(OsStr::new(r"E:\Data")), Some(cwd), Some(exe)),
            Path::new(r"E:\Data")
        );
        assert_eq!(
            resolve_home(Some(OsStr::new("portable")), Some(cwd), Some(exe)),
            Path::new(r"D:\Work\portable")
        );
    }
}
