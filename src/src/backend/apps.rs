use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use tokio::process::Command;

use crate::backend::traits::{AppInfo, BackendError};

const APP_CACHE_TTL: Duration = Duration::from_secs(5);

/// Parsed XDG `.desktop` application entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopApp {
    pub id: String,
    pub name: String,
    pub exec: String,
    pub path: PathBuf,
}

impl From<&DesktopApp> for AppInfo {
    fn from(app: &DesktopApp) -> Self {
        Self {
            id: app.id.clone(),
            name: app.name.clone(),
        }
    }
}

/// Scans standard XDG application directories for visible desktop apps (cached briefly for speed).
pub fn scan_applications() -> Vec<DesktopApp> {
    type AppCache = Mutex<Option<(Instant, Vec<DesktopApp>)>>;
    static CACHE: OnceLock<AppCache> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = lock.lock()
        && let Some((ts, cached)) = guard.as_ref()
        && ts.elapsed() < APP_CACHE_TTL
    {
        return cached.clone();
    }

    let dirs = application_dirs();
    // Iterate lowest-precedence -> highest-precedence so user overrides system entries.
    let mut by_id: BTreeMap<String, Option<DesktopApp>> = BTreeMap::new();

    for dir in dirs.into_iter().rev() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            let Ok(contents) = fs::read_to_string(&path) else {
                continue;
            };
            // Hidden=true in user override masks system entry.
            let parsed = parse_desktop_entry(&id, &path, &contents);
            by_id.insert(id, parsed);
        }
    }

    let mut apps: Vec<DesktopApp> = by_id.into_values().flatten().collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    if let Ok(mut guard) = lock.lock() {
        *guard = Some((Instant::now(), apps.clone()));
    }
    apps
}

/// Finds a matching application by exact ID, exact name, or case-insensitive substring.
pub fn find_application<'a>(apps: &'a [DesktopApp], query: &str) -> Option<&'a DesktopApp> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let q_no_ext = q.strip_suffix(".desktop").unwrap_or(q);
    let q_lower = q_no_ext.to_lowercase();

    apps.iter()
        .find(|a| a.id == q_no_ext)
        .or_else(|| apps.iter().find(|a| a.id.to_lowercase() == q_lower))
        .or_else(|| apps.iter().find(|a| a.name.to_lowercase() == q_lower))
        .or_else(|| {
            apps.iter().find(|a| {
                a.id.to_lowercase().contains(&q_lower) || a.name.to_lowercase().contains(&q_lower)
            })
        })
}

/// Returns up to 3 closest application suggestions (`Name [id]`) for typo recovery.
pub fn suggest_applications(apps: &[DesktopApp], query: &str) -> Vec<String> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(usize, String)> = apps
        .iter()
        .filter_map(|app| {
            let best_token = app
                .id
                .split(['-', '.', '_'])
                .chain(app.name.split_whitespace())
                .map(|tok| levenshtein(&q, &tok.to_lowercase()))
                .min()
                .unwrap_or(usize::MAX);
            let d_id = levenshtein(&q, &app.id.to_lowercase());
            let d_name = levenshtein(&q, &app.name.to_lowercase());
            let best = best_token.min(d_id).min(d_name);
            (best <= (q.len() / 2).max(2)).then(|| (best, format!("{} [{}]", app.name, app.id)))
        })
        .collect();
    scored.sort_by_key(|(d, _)| *d);
    scored.into_iter().take(3).map(|(_, s)| s).collect()
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0; b_chars.len() + 1];
    for (i, ca) in a.chars().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

/// Launches a `.desktop` entry detached on the desktop session without invoking a shell.
pub async fn launch_application(app: &DesktopApp) -> Result<(), BackendError> {
    if command_succeeds("gio", &["launch".into(), app.path.display().to_string()]).await {
        return Ok(());
    }
    if command_succeeds("gtk-launch", std::slice::from_ref(&app.id)).await {
        return Ok(());
    }

    let argv = parse_desktop_exec_args(&app.exec);
    let Some(program) = argv.first() else {
        return Err(BackendError::Unavailable(format!(
            "cannot launch '{}' ({})",
            app.name, app.id
        )));
    };

    let mut child = Command::new(program)
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| BackendError::Unavailable(format!("launching {}: {e}", app.id)))?;

    // Reap launched process asynchronously to prevent zombie accumulation.
    tokio::spawn(async move {
        let _ = child.wait().await;
    });

    Ok(())
}

/// Opens a file path, `~/...` path, directory, or URL with its default handler.
pub async fn open_target(target: &str) -> Result<String, BackendError> {
    let expanded = validate_open_target(target)?;

    if command_succeeds("gio", &["open".into(), expanded.clone()]).await {
        return Ok(expanded);
    }
    if command_succeeds("xdg-open", std::slice::from_ref(&expanded)).await {
        return Ok(expanded);
    }

    Err(BackendError::Unavailable(format!(
        "failed to open '{expanded}' via gio or xdg-open"
    )))
}

fn validate_open_target(target: &str) -> Result<String, BackendError> {
    let expanded = expand_tilde(target.trim())?;
    if expanded.is_empty() {
        return Err(BackendError::InvalidTarget("target cannot be empty".into()));
    }
    if expanded.starts_with('-') {
        return Err(BackendError::InvalidTarget(
            "target cannot start with '-'".into(),
        ));
    }
    if expanded.chars().any(|c| c.is_control()) {
        return Err(BackendError::InvalidTarget(
            "target cannot contain control characters".into(),
        ));
    }
    let lower = expanded.to_ascii_lowercase();
    if ["javascript:", "vbscript:", "data:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
    {
        return Err(BackendError::PermissionDenied(format!(
            "blocked unsafe URI scheme in open target: '{expanded}'"
        )));
    }
    Ok(expanded)
}

async fn command_succeeds(bin: &str, args: &[String]) -> bool {
    let Ok(mut child) = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };

    match tokio::time::timeout(std::time::Duration::from_secs(3), child.wait()).await {
        Ok(Ok(status)) => status.success(),
        // If xdg-open stays attached to the opened viewer, reap it in the background.
        Err(_) => {
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            true
        }
        Ok(Err(_)) => false,
    }
}

fn application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();
    let mut push_unique = |p: PathBuf| {
        if seen.insert(p.clone()) {
            dirs.push(p);
        }
    };

    if let Ok(data_home) = std::env::var("XDG_DATA_HOME")
        && !data_home.trim().is_empty()
    {
        push_unique(PathBuf::from(data_home).join("applications"));
    } else if let Ok(home) = std::env::var("HOME") {
        push_unique(PathBuf::from(&home).join(".local/share/applications"));
    }

    if let Ok(home) = std::env::var("HOME") {
        push_unique(PathBuf::from(home).join(".local/share/flatpak/exports/share/applications"));
    }

    if let Ok(data_dirs) = std::env::var("XDG_DATA_DIRS") {
        for base in data_dirs.split(':').filter(|s| !s.is_empty()) {
            push_unique(PathBuf::from(base).join("applications"));
        }
    } else {
        push_unique(PathBuf::from("/usr/local/share/applications"));
        push_unique(PathBuf::from("/usr/share/applications"));
    }

    push_unique(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    push_unique(PathBuf::from("/var/lib/snapd/desktop/applications"));
    dirs
}

/// Parses `[Desktop Entry]` section, returning `None` if hidden/non-app.
pub fn parse_desktop_entry(id: &str, path: &Path, raw: &str) -> Option<DesktopApp> {
    let mut in_entry = false;
    let mut entry_type = None;
    let mut name = None;
    let mut exec = None;
    let mut no_display = false;
    let mut hidden = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "Type" => entry_type = Some(value),
            "Name" => name = Some(value.to_string()),
            "Exec" => exec = Some(value.to_string()),
            "NoDisplay" => no_display = value.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if entry_type != Some("Application") || no_display || hidden {
        return None;
    }

    Some(DesktopApp {
        id: id.to_string(),
        name: name?,
        exec: exec.unwrap_or_default(),
        path: path.to_path_buf(),
    })
}

/// Tokenizes a `.desktop` `Exec=` line directly into `argv` without invoking `/bin/sh`.
pub fn parse_desktop_exec_args(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut quote_char = '"';
    let mut chars = exec.chars().peekable();

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '\\'
                && let Some(&next) = chars.peek()
                && matches!(next, '"' | '\\' | '$' | '`')
            {
                chars.next();
                current.push(next);
                continue;
            }
            if c == quote_char {
                in_quotes = false;
            } else {
                current.push(c);
            }
            continue;
        }

        match c {
            '"' | '\'' => {
                in_quotes = true;
                quote_char = c;
            }
            '\\' => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            c if c.is_whitespace() => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            '%' => {
                if let Some(&next) = chars.peek() {
                    if next == '%' {
                        chars.next();
                        current.push('%');
                        continue;
                    }
                    if matches!(
                        next,
                        'f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'i' | 'c' | 'k' | 'v' | 'm'
                    ) {
                        chars.next();
                        continue;
                    }
                }
                current.push('%');
            }
            _ => current.push(c),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

#[cfg(test)]
pub fn strip_desktop_field_codes(exec: &str) -> String {
    parse_desktop_exec_args(exec).join(" ")
}

pub fn expand_tilde(target: &str) -> Result<String, BackendError> {
    if target == "~" {
        return std::env::var("HOME").map_err(|_| BackendError::Internal("HOME is not set".into()));
    }
    if let Some(rest) = target.strip_prefix("~/") {
        let home =
            std::env::var("HOME").map_err(|_| BackendError::Internal("HOME is not set".into()))?;
        return Ok(format!("{home}/{rest}"));
    }
    Ok(target.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_and_hidden_desktop_entries() {
        let valid = "\
[Desktop Entry]
Type=Application
Name=Google Chrome
Exec=/usr/bin/google-chrome-stable %U
NoDisplay=false

[Desktop Action new-window]
Name=New Window
Exec=/usr/bin/google-chrome-stable --new-window
";
        let app = parse_desktop_entry(
            "google-chrome",
            Path::new("/usr/share/applications/google-chrome.desktop"),
            valid,
        )
        .unwrap();
        assert_eq!(app.name, "Google Chrome");
        assert_eq!(
            strip_desktop_field_codes(&app.exec),
            "/usr/bin/google-chrome-stable"
        );
        assert_eq!(
            parse_desktop_exec_args(r#""/opt/My App/bin" --flag="a b" %U"#),
            vec!["/opt/My App/bin", "--flag=a b"]
        );

        let hidden = "\
[Desktop Entry]
Type=Application
Name=Helper
Exec=/usr/bin/helper
NoDisplay=true
";
        assert!(parse_desktop_entry("helper", Path::new("/tmp/h.desktop"), hidden).is_none());
    }

    #[test]
    fn finds_applications_by_id_or_name() {
        let apps = vec![
            DesktopApp {
                id: "com.microsoft.VSCode".into(),
                name: "Visual Studio Code".into(),
                exec: "code %F".into(),
                path: PathBuf::from("/usr/share/applications/com.microsoft.VSCode.desktop"),
            },
            DesktopApp {
                id: "google-chrome".into(),
                name: "Google Chrome".into(),
                exec: "google-chrome %U".into(),
                path: PathBuf::from("/usr/share/applications/google-chrome.desktop"),
            },
        ];

        assert_eq!(
            find_application(&apps, "google-chrome.desktop").unwrap().id,
            "google-chrome"
        );
        assert_eq!(
            find_application(&apps, "visual studio code").unwrap().id,
            "com.microsoft.VSCode"
        );
        assert_eq!(
            find_application(&apps, "chrome").unwrap().id,
            "google-chrome"
        );
        assert!(find_application(&apps, "nonexistent").is_none());
        let hints = suggest_applications(&apps, "chorme");
        assert!(hints.iter().any(|h| h.contains("google-chrome")));
    }

    #[test]
    fn validates_open_target_safely() {
        assert!(validate_open_target("").is_err());
        assert!(validate_open_target("-rf").is_err());
        assert!(validate_open_target("--help").is_err());
        assert!(validate_open_target("foo\nbar").is_err());
        assert!(validate_open_target("javascript:alert(1)").is_err());
        assert!(validate_open_target("DATA:text/html,hi").is_err());
        assert_eq!(
            validate_open_target("https://example.com").unwrap(),
            "https://example.com"
        );
    }
}
