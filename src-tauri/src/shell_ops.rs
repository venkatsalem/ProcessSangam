use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use crate::types::{ActionResult, ServiceConfig, ShellKind};

/// Write a file via a sibling temp file + rename, falling back to in-place write on Windows
/// if the destination is momentarily held open.
pub fn write_file_atomic(file_path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = file_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create directory {}: {}", parent.display(), e))?;
        }
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp_path = file_path.with_extension(format!(
        "{}.{}.{}.tmp",
        file_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("tmp"),
        std::process::id(),
        stamp
    ));
    fs::write(&tmp_path, content.as_bytes())
        .map_err(|e| format!("Failed to write temp file {}: {}", tmp_path.display(), e))?;

    if fs::rename(&tmp_path, file_path).is_err() {
        let write_res = fs::write(file_path, content.as_bytes())
            .map_err(|e| format!("Failed to write {}: {}", file_path.display(), e));
        let _ = fs::remove_file(&tmp_path);
        return write_res;
    }
    Ok(())
}

/// Copy an unreadable config file aside so it is not lost on subsequent saves.
pub fn backup_unreadable_file(file_path: &Path) -> Option<String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = format!("{}.corrupt-{}.bak", file_path.display(), stamp);
    match fs::copy(file_path, &backup) {
        Ok(_) => Some(backup),
        Err(_) => None,
    }
}

/// Normalize multi-line service commands into a single chained shell command.
pub fn normalize_shell_command(command: &str) -> String {
    let lines: Vec<&str> = command
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();

    if lines.len() <= 1 {
        return lines
            .first()
            .map(|s| (*s).to_owned())
            .unwrap_or_else(|| command.trim().to_owned());
    }

    let continuation = if cfg!(windows) { '^' } else { '\\' };
    let mut combined = String::new();

    for (i, line) in lines.iter().enumerate() {
        if i == 0 {
            combined.push_str(line);
            continue;
        }

        if combined.ends_with(continuation) {
            let trimmed = combined[..combined.len() - continuation.len_utf8()].trim_end();
            combined = format!("{} {}", trimmed, line);
        } else if combined.ends_with("&&")
            || combined.ends_with("||")
            || combined.ends_with('&')
            || combined.ends_with(';')
            || line.starts_with("&&")
            || line.starts_with("||")
        {
            combined = format!("{} {}", combined, line);
        } else {
            combined = format!("{} && {}", combined, line);
        }
    }

    combined
}

/// Resolve the baseline process environment (loading login-shell env on macOS/Linux when
/// launched from Finder/Dock without a terminal session).
pub fn load_login_shell_env() -> HashMap<String, String> {
    #[allow(unused_mut)]
    let mut env_map: HashMap<String, String> = std::env::vars().collect();

    #[cfg(not(windows))]
    {
        use std::collections::HashSet;
        let from_terminal = env_map.contains_key("SHLVL") || env_map.contains_key("TERM");
        if !from_terminal {
            let shell = env_map
                .get("SHELL")
                .cloned()
                .unwrap_or_else(|| {
                    if cfg!(target_os = "macos") {
                        "/bin/zsh".to_owned()
                    } else {
                        "/bin/sh".to_owned()
                    }
                });

            let mark = format!("__MSC_ENV_{:08x}__", rand::random::<u32>());
            let script = format!("printf '{}'; env; printf '{}'", mark, mark);
            if let Ok(output) = Command::new(&shell).args(["-ilc", &script]).output() {
                let text = String::from_utf8_lossy(&output.stdout);
                if let (Some(start), Some(end)) = (text.find(&mark), text.rfind(&mark)) {
                    if end > start + mark.len() {
                        let block = &text[start + mark.len()..end];
                        for line in block.lines() {
                            if let Some((k, v)) = line.split_once('=') {
                                if matches!(k, "PWD" | "OLDPWD" | "SHLVL" | "_") || k.is_empty() {
                                    continue;
                                }
                                env_map.insert(k.to_owned(), v.to_owned());
                            }
                        }
                    }
                }
            }
        }

        // Ensure common Homebrew / MacPorts / standard Unix bin dirs are present on PATH.
        let common_dirs = [
            "/opt/homebrew/bin",
            "/opt/homebrew/sbin",
            "/usr/local/bin",
            "/opt/local/bin",
            "/usr/bin",
            "/bin",
            "/usr/sbin",
            "/sbin",
        ];
        let existing = env_map.get("PATH").cloned().unwrap_or_default();
        let mut seen: HashSet<String> = existing
            .split(':')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_owned())
            .collect();
        let mut parts: Vec<String> = existing
            .split(':')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_owned())
            .collect();
        for dir in common_dirs {
            if !seen.contains(dir) {
                seen.insert(dir.to_owned());
                parts.push(dir.to_owned());
            }
        }
        env_map.insert("PATH".to_owned(), parts.join(":"));
    }

    env_map
}

#[tauri::command]
pub fn show_in_explorer(app: AppHandle, folder_path: String) -> ActionResult {
    let pb = Path::new(&folder_path);
    if !pb.is_dir() {
        return ActionResult {
            ok: false,
            error: Some(format!("Working directory does not exist: {}", folder_path)),
        };
    }

    match app.opener().open_path(&folder_path, None::<&str>) {
        Ok(_) => ActionResult {
            ok: true,
            error: None,
        },
        Err(e) => ActionResult {
            ok: false,
            error: Some(e.to_string()),
        },
    }
}

#[tauri::command]
pub fn open_terminal(folder_path: String) -> ActionResult {
    let pb = Path::new(&folder_path);
    if !pb.is_dir() {
        return ActionResult {
            ok: false,
            error: Some(format!("Working directory does not exist: {}", folder_path)),
        };
    }

    #[cfg(windows)]
    {
        if Command::new("wt.exe")
            .args(["-d", &folder_path])
            .current_dir(pb)
            .spawn()
            .is_ok()
        {
            return ActionResult {
                ok: true,
                error: None,
            };
        }

        return match Command::new("cmd.exe")
            .args(["/c", "start", "", "cmd.exe"])
            .current_dir(pb)
            .spawn()
        {
            Ok(_) => ActionResult {
                ok: true,
                error: None,
            },
            Err(e) => ActionResult {
                ok: false,
                error: Some(e.to_string()),
            },
        };
    }

    #[cfg(target_os = "macos")]
    {
        return match Command::new("open").args(["-a", "Terminal", &folder_path]).output() {
            Ok(out) if out.status.success() => ActionResult {
                ok: true,
                error: None,
            },
            Ok(out) => ActionResult {
                ok: false,
                error: Some(format!(
                    "Could not open Terminal: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )),
            },
            Err(e) => ActionResult {
                ok: false,
                error: Some(format!("Could not open Terminal: {}", e)),
            },
        };
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let candidates: Vec<(&str, Vec<String>)> = vec![
            ("x-terminal-emulator", vec![]),
            ("xdg-terminal-exec", vec![]),
            ("gnome-terminal", vec![format!("--working-directory={}", folder_path)]),
            ("konsole", vec!["--workdir".to_owned(), folder_path.clone()]),
            ("xfce4-terminal", vec![format!("--working-directory={}", folder_path)]),
            ("xterm", vec![]),
        ];
        for (cmd, args) in candidates {
            if Command::new(cmd).args(&args).current_dir(pb).spawn().is_ok() {
                return ActionResult {
                    ok: true,
                    error: None,
                };
            }
        }
        ActionResult {
            ok: false,
            error: Some("No terminal emulator found.".to_owned()),
        }
    }
}

#[tauri::command]
pub fn write_clipboard(text: String) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| format!("Clipboard error: {}", e))?;
    cb.set_text(text)
        .map_err(|e| format!("Failed to write clipboard: {}", e))
}



#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub program: String,
    pub args: Vec<String>,
}

fn path_is_executable_file(path: &Path) -> bool {
    path.is_file()
}

fn find_on_path(file_name: &str, exclude_system32: bool) -> Option<String> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        if exclude_system32 && cfg!(windows) {
            let lower = dir.to_string_lossy().to_lowercase();
            if lower.contains("\\windows\\system32") || lower.contains("/windows/system32") {
                continue;
            }
        }
        let candidate = dir.join(file_name);
        if path_is_executable_file(&candidate) {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}

fn resolve_powershell_executable() -> Result<String, String> {
    if cfg!(windows) {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(pf) = env::var("ProgramFiles") {
            candidates.push(PathBuf::from(&pf).join("PowerShell").join("7").join("pwsh.exe"));
            candidates.push(
                PathBuf::from(&pf)
                    .join("PowerShell")
                    .join("7-preview")
                    .join("pwsh.exe"),
            );
        }
        if let Ok(pf86) = env::var("ProgramFiles(x86)") {
            candidates.push(PathBuf::from(&pf86).join("PowerShell").join("7").join("pwsh.exe"));
        }
        if let Ok(local) = env::var("LOCALAPPDATA") {
            candidates.push(
                PathBuf::from(&local)
                    .join("Microsoft")
                    .join("WindowsApps")
                    .join("pwsh.exe"),
            );
        }
        for cand in candidates {
            if path_is_executable_file(&cand) {
                return Ok(cand.to_string_lossy().into_owned());
            }
        }
        if let Some(found) = find_on_path("pwsh.exe", false) {
            return Ok(found);
        }
        // Windows PowerShell 5.1 is always present on supported Windows versions.
        return Ok(find_on_path("powershell.exe", false).unwrap_or_else(|| "powershell.exe".to_owned()));
    }

    for cand in ["/opt/homebrew/bin/pwsh", "/usr/local/bin/pwsh", "/usr/bin/pwsh"] {
        if path_is_executable_file(Path::new(cand)) {
            return Ok(cand.to_owned());
        }
    }
    find_on_path("pwsh", false).ok_or_else(|| {
        "PowerShell (pwsh) is not installed. Install it with `brew install --cask powershell`."
            .to_owned()
    })
}

fn resolve_cmd_executable() -> Result<String, String> {
    if cfg!(windows) {
        return Ok(find_on_path("cmd.exe", false).unwrap_or_else(|| "cmd.exe".to_owned()));
    }
    Err("CMD is only available on Windows.".to_owned())
}

fn git_bash_candidate(name: &str) -> Option<String> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(v) = env::var(key) {
            roots.push(PathBuf::from(v).join("Git"));
        }
    }
    if let Ok(local) = env::var("LOCALAPPDATA") {
        roots.push(PathBuf::from(local).join("Programs").join("Git"));
        roots.push(PathBuf::from(env::var("LOCALAPPDATA").unwrap_or_default()).join("Git"));
    }
    let rels: &[&str] = if name == "bash.exe" {
        &[r"bin\bash.exe", r"usr\bin\bash.exe"]
    } else {
        &[r"usr\bin\sh.exe", r"bin\sh.exe"]
    };
    for root in roots {
        for rel in rels {
            let cand = root.join(rel);
            if path_is_executable_file(&cand) {
                return Some(cand.to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn resolve_bash_executable() -> Result<String, String> {
    if cfg!(windows) {
        if let Some(found) = git_bash_candidate("bash.exe") {
            return Ok(found);
        }
        // Only accept a PATH bash if it is not the unconfigured WSL stub in System32.
        return find_on_path("bash.exe", true)
            .ok_or_else(|| "Git Bash was not found. Install Git for Windows to use Bash scripts.".to_owned());
    }
    for cand in ["/opt/homebrew/bin/bash", "/usr/local/bin/bash", "/bin/bash"] {
        if path_is_executable_file(Path::new(cand)) {
            return Ok(cand.to_owned());
        }
    }
    find_on_path("bash", false).ok_or_else(|| "bash is not installed.".to_owned())
}

fn resolve_zsh_executable() -> Result<String, String> {
    if cfg!(windows) {
        return find_on_path("zsh.exe", false)
            .ok_or_else(|| "zsh is not installed or not on PATH.".to_owned());
    }
    for cand in ["/bin/zsh", "/usr/bin/zsh", "/opt/homebrew/bin/zsh", "/usr/local/bin/zsh"] {
        if path_is_executable_file(Path::new(cand)) {
            return Ok(cand.to_owned());
        }
    }
    find_on_path("zsh", false).ok_or_else(|| "zsh is not installed.".to_owned())
}

fn resolve_sh_executable() -> Result<String, String> {
    if cfg!(windows) {
        if let Some(found) = git_bash_candidate("sh.exe") {
            return Ok(found);
        }
        return find_on_path("sh.exe", true)
            .ok_or_else(|| "sh was not found. Install Git for Windows to use sh scripts.".to_owned());
    }
    for cand in ["/bin/sh", "/usr/bin/sh"] {
        if path_is_executable_file(Path::new(cand)) {
            return Ok(cand.to_owned());
        }
    }
    find_on_path("sh", false).ok_or_else(|| "sh is not installed.".to_owned())
}

pub fn resolve_shell_executable(shell: ShellKind) -> Result<String, String> {
    match shell {
        ShellKind::Powershell => resolve_powershell_executable(),
        ShellKind::Cmd => resolve_cmd_executable(),
        ShellKind::Bash => resolve_bash_executable(),
        ShellKind::Zsh => resolve_zsh_executable(),
        ShellKind::Sh => resolve_sh_executable(),
        ShellKind::Auto => {
            if cfg!(windows) {
                resolve_cmd_executable()
            } else {
                resolve_sh_executable()
            }
        }
    }
}

fn encode_utf16le_base64(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        for b in unit.to_le_bytes() {
            bytes.push(b);
        }
    }
    base64_encode(&bytes)
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((bytes.len() + 2) / 3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn script_extension(script_path: &str) -> String {
    Path::new(script_path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase()
}

fn split_shell_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut has_token = false;
    let mut chars = input.chars();
    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                cur.push(c);
            }
            has_token = true;
            continue;
        }
        if in_double {
            if c == '"' {
                in_double = false;
            } else if c == '\\' {
                if let Some(next) = chars.next() {
                    if next == '"' || next == '\\' {
                        cur.push(next);
                    } else {
                        cur.push(c);
                        cur.push(next);
                    }
                } else {
                    cur.push(c);
                }
            } else {
                cur.push(c);
            }
            has_token = true;
            continue;
        }
        match c {
            '\'' => {
                in_single = true;
                has_token = true;
            }
            '"' => {
                in_double = true;
                has_token = true;
            }
            '\\' => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
                has_token = true;
            }
            ch if ch.is_whitespace() => {
                if has_token {
                    out.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            _ => {
                cur.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        out.push(cur);
    }
    out
}

fn shell_quote_posix(value: &str) -> String {
    if value.is_empty() {
        return "''".to_owned();
    }
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '=' | '+' | '@'))
    {
        return value.to_owned();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}


fn posix_friendly_path(path: &str) -> String {
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    }
}

fn inline_cmd_default(command_text: &str) -> String {
    normalize_shell_command(command_text)
}

pub fn build_launch_spec(cfg: &ServiceConfig, command_text: &str) -> Result<LaunchSpec, String> {
    let script_path = cfg
        .script_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(sp) = script_path {
        let ext = script_extension(sp);
        let shell = cfg.shell;
        let effective_shell = if shell == ShellKind::Auto {
            match ext.as_str() {
                "py" => {
                    let prog = if cfg!(windows) { "python" } else { "python3" };
                    let mut args = vec![sp.to_owned()];
                    args.extend(split_shell_args(command_text));
                    return Ok(LaunchSpec {
                        program: prog.to_owned(),
                        args,
                    });
                }
                "js" | "mjs" | "cjs" => {
                    let mut args = vec![sp.to_owned()];
                    args.extend(split_shell_args(command_text));
                    return Ok(LaunchSpec {
                        program: "node".to_owned(),
                        args,
                    });
                }
                "ps1" => ShellKind::Powershell,
                "bat" | "cmd" => {
                    if !cfg!(windows) {
                        return Err(format!(
                            "Batch script \"{}\" can only be executed on Windows.",
                            sp
                        ));
                    }
                    ShellKind::Cmd
                }
                "sh" => ShellKind::Bash,
                "zsh" => ShellKind::Zsh,
                _ => {
                    if cfg!(windows) {
                        ShellKind::Cmd
                    } else {
                        ShellKind::Sh
                    }
                }
            }
        } else {
            shell
        };

        return match effective_shell {
            ShellKind::Powershell => {
                let program = resolve_powershell_executable()?;
                let mut args = vec![
                    "-NoProfile".to_owned(),
                    "-ExecutionPolicy".to_owned(),
                    "Bypass".to_owned(),
                    "-File".to_owned(),
                    sp.to_owned(),
                ];
                args.extend(split_shell_args(command_text));
                Ok(LaunchSpec { program, args })
            }
            ShellKind::Cmd => {
                let program = resolve_cmd_executable()?;
                let mut full = format!("\"{}\"", sp);
                let args_text = command_text.trim();
                if !args_text.is_empty() {
                    full.push(' ');
                    full.push_str(args_text);
                }
                Ok(LaunchSpec {
                    program,
                    args: vec!["/d".to_owned(), "/s".to_owned(), "/c".to_owned(), full],
                })
            }
            ShellKind::Bash | ShellKind::Zsh | ShellKind::Sh => {
                let program = resolve_shell_executable(effective_shell)?;
                let mut args = vec![posix_friendly_path(sp)];
                args.extend(split_shell_args(command_text));
                Ok(LaunchSpec { program, args })
            }
            ShellKind::Auto => unreachable!(),
        };
    }

    match cfg.shell {
        ShellKind::Auto => {
            if cfg!(windows) {
                let program = resolve_cmd_executable()?;
                Ok(LaunchSpec {
                    program,
                    args: vec![
                        "/d".to_owned(),
                        "/s".to_owned(),
                        "/c".to_owned(),
                        inline_cmd_default(command_text),
                    ],
                })
            } else {
                let program = resolve_sh_executable()?;
                Ok(LaunchSpec {
                    program,
                    args: vec!["-c".to_owned(), inline_cmd_default(command_text)],
                })
            }
        }
        ShellKind::Powershell => {
            let program = resolve_powershell_executable()?;
            let mut args = vec!["-NoProfile".to_owned()];
            if cfg.kind != crate::types::ProcessKind::Task {
                args.push("-NonInteractive".to_owned());
            }
            args.push("-EncodedCommand".to_owned());
            args.push(encode_utf16le_base64(command_text));
            Ok(LaunchSpec { program, args })
        }
        ShellKind::Cmd => {
            let program = resolve_cmd_executable()?;
            Ok(LaunchSpec {
                program,
                args: vec![
                    "/d".to_owned(),
                    "/s".to_owned(),
                    "/c".to_owned(),
                    inline_cmd_default(command_text),
                ],
            })
        }
        ShellKind::Bash | ShellKind::Zsh | ShellKind::Sh => {
            let program = resolve_shell_executable(cfg.shell)?;
            Ok(LaunchSpec {
                program,
                args: vec!["-c".to_owned(), command_text.to_owned()],
            })
        }
    }
}

/// Build a command that keeps an interactive terminal open after it finishes.
pub fn build_terminal_spec(cfg: &ServiceConfig, command_text: &str) -> Result<LaunchSpec, String> {
    let base = build_launch_spec(cfg, command_text)?;
    let script_path = cfg
        .script_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Script runners (python/node) run directly; keep the terminal open where possible.
    if script_path.is_some() && cfg.shell == ShellKind::Auto {
        let ext = script_extension(script_path.unwrap());
        if ext == "py" || matches!(ext.as_str(), "js" | "mjs" | "cjs") {
            return Ok(base);
        }
    }

    let effective = if cfg.shell == ShellKind::Auto {
        if let Some(sp) = script_path {
            match script_extension(sp).as_str() {
                "ps1" => ShellKind::Powershell,
                "bat" | "cmd" => ShellKind::Cmd,
                "sh" => ShellKind::Bash,
                "zsh" => ShellKind::Zsh,
                _ => {
                    if cfg!(windows) {
                        ShellKind::Cmd
                    } else {
                        ShellKind::Sh
                    }
                }
            }
        } else if cfg!(windows) {
            ShellKind::Cmd
        } else {
            ShellKind::Sh
        }
    } else {
        cfg.shell
    };

    match effective {
        ShellKind::Powershell => {
            let program = resolve_powershell_executable()?;
            if let Some(sp) = script_path {
                let mut args = vec![
                    "-NoProfile".to_owned(),
                    "-ExecutionPolicy".to_owned(),
                    "Bypass".to_owned(),
                    "-NoExit".to_owned(),
                    "-File".to_owned(),
                    sp.to_owned(),
                ];
                args.extend(split_shell_args(command_text));
                Ok(LaunchSpec { program, args })
            } else {
                Ok(LaunchSpec {
                    program,
                    args: vec![
                        "-NoProfile".to_owned(),
                        "-NoExit".to_owned(),
                        "-EncodedCommand".to_owned(),
                        encode_utf16le_base64(command_text),
                    ],
                })
            }
        }
        ShellKind::Cmd => {
            let program = resolve_cmd_executable()?;
            let payload = if let Some(sp) = script_path {
                let mut s = format!("\"{}\"", sp);
                let args_text = command_text.trim();
                if !args_text.is_empty() {
                    s.push(' ');
                    s.push_str(args_text);
                }
                s
            } else {
                inline_cmd_default(command_text)
            };
            Ok(LaunchSpec {
                program,
                args: vec!["/d".to_owned(), "/k".to_owned(), payload],
            })
        }
        ShellKind::Bash | ShellKind::Zsh | ShellKind::Sh => {
            let program = resolve_shell_executable(effective)?;
            let run_part = if let Some(sp) = script_path {
                let mut parts = vec![
                    shell_quote_posix(&posix_friendly_path(&program)),
                    shell_quote_posix(&posix_friendly_path(sp)),
                ];
                for a in split_shell_args(command_text) {
                    parts.push(shell_quote_posix(&a));
                }
                parts.join(" ")
            } else {
                command_text.to_owned()
            };
            let keep_open = format!(
                "{}; exec {} -i",
                run_part,
                shell_quote_posix(&posix_friendly_path(&program))
            );
            Ok(LaunchSpec {
                program,
                args: vec!["-c".to_owned(), keep_open],
            })
        }
        ShellKind::Auto => unreachable!(),
    }
}

pub fn launch_in_terminal(
    cwd: &str,
    spec: &LaunchSpec,
    env_map: &HashMap<String, String>,
) -> ActionResult {
    if !Path::new(cwd).is_dir() {
        return ActionResult {
            ok: false,
            error: Some(format!("Working directory does not exist: {}", cwd)),
        };
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .current_dir(cwd)
            .env_clear()
            .envs(env_map)
            .creation_flags(CREATE_NEW_CONSOLE);
        return match cmd.spawn() {
            Ok(_) => ActionResult {
                ok: true,
                error: None,
            },
            Err(e) => ActionResult {
                ok: false,
                error: Some(format!("Could not open terminal: {}", e)),
            },
        };
    }

    #[cfg(target_os = "macos")]
    {
        let mut parts = Vec::new();
        parts.push(format!("cd {}", shell_quote_posix(cwd)));
        parts.push(shell_quote_posix(&spec.program));
        for arg in &spec.args {
            parts.push(shell_quote_posix(arg));
        }
        let cmdline = parts.join(" ");
        let escaped = cmdline.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "tell application \"Terminal\"\n  activate\n  do script \"{}\"\nend tell",
            escaped
        );
        return match Command::new("osascript").args(["-e", &script]).output() {
            Ok(out) if out.status.success() => ActionResult {
                ok: true,
                error: None,
            },
            Ok(out) => ActionResult {
                ok: false,
                error: Some(format!(
                    "Could not open Terminal: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )),
            },
            Err(e) => ActionResult {
                ok: false,
                error: Some(format!("Could not open Terminal: {}", e)),
            },
        };
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let candidates: Vec<(&str, Vec<String>)> = vec![
            ("x-terminal-emulator", {
                let mut v = vec!["-e".to_owned()];
                v.push(spec.program.clone());
                v.extend(spec.args.iter().cloned());
                v
            }),
            ("gnome-terminal", {
                let mut v = vec!["--".to_owned()];
                v.push(spec.program.clone());
                v.extend(spec.args.iter().cloned());
                v
            }),
            ("konsole", {
                let mut v = vec!["-e".to_owned()];
                v.push(spec.program.clone());
                v.extend(spec.args.iter().cloned());
                v
            }),
            ("xfce4-terminal", {
                let mut v = vec!["-x".to_owned()];
                v.push(spec.program.clone());
                v.extend(spec.args.iter().cloned());
                v
            }),
            ("xterm", {
                let mut v = vec!["-e".to_owned()];
                v.push(spec.program.clone());
                v.extend(spec.args.iter().cloned());
                v
            }),
        ];
        for (prog, args) in candidates {
            let mut cmd = Command::new(prog);
            cmd.args(&args)
                .current_dir(cwd)
                .env_clear()
                .envs(env_map);
            if cmd.spawn().is_ok() {
                return ActionResult {
                    ok: true,
                    error: None,
                };
            }
        }
        ActionResult {
            ok: false,
            error: Some("No terminal emulator found.".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_multiline_commands_and_comments() {
        let cmd = "# comment\nmvn compile\nmvn spring-boot:run\n";
        assert_eq!(normalize_shell_command(cmd), "mvn compile && mvn spring-boot:run");

        let explicit = "echo one &&\necho two";
        assert_eq!(normalize_shell_command(explicit), "echo one && echo two");
    }

    #[test]
    fn splits_shell_arguments_with_quotes() {
        assert_eq!(
            split_shell_args("--topic 'orders events' --count 5"),
            vec!["--topic", "orders events", "--count", "5"]
        );
        assert_eq!(split_shell_args(""), Vec::<String>::new());
    }

    #[test]
    fn encodes_utf16le_powershell_commands() {
        // "echo hi" -> UTF-16LE base64
        assert_eq!(encode_utf16le_base64("echo hi"), "ZQBjAGgAbwAgAGgAaQA=");
    }

    fn test_service_config(shell: ShellKind, command: &str) -> ServiceConfig {
        ServiceConfig {
            id: "t".to_owned(),
            name: "T".to_owned(),
            group: "Default".to_owned(),
            service_type: crate::types::ServiceType::Shell,
            command: command.to_owned(),
            cwd: ".".to_owned(),
            env: None,
            ports: None,
            ready_pattern: None,
            startup_delay_ms: None,
            auto_scroll_default: None,
            order: None,
            kind: crate::types::ProcessKind::Task,
            description: None,
            shell,
            script_path: None,
            stdin_template: None,
            confirm_before_run: None,
            dangerous: None,
            clear_logs_on_run: None,
        }
    }

    #[test]
    fn auto_inline_command_uses_platform_default_and_normalizes_lines() {
        let cfg = test_service_config(ShellKind::Auto, "echo one\necho two");
        let spec = build_launch_spec(&cfg, &cfg.command).expect("spec");
        if cfg!(windows) {
            assert!(spec.program.to_lowercase().ends_with("cmd.exe"));
            assert!(spec.args.iter().any(|a| a == "echo one && echo two"));
        } else {
            assert!(spec.program.ends_with("sh"));
            assert_eq!(spec.args.last().map(String::as_str), Some("echo one && echo two"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_powershell_inline_uses_utf16_base64() {
        let script = "Write-Host 'one'\nWrite-Host 'two'";
        let cfg = test_service_config(ShellKind::Powershell, script);
        let spec = build_launch_spec(&cfg, script).expect("spec");
        let enc_idx = spec
            .args
            .iter()
            .position(|a| a == "-EncodedCommand")
            .expect("encoded flag");
        assert_eq!(spec.args.get(enc_idx + 1).map(String::as_str), Some(encode_utf16le_base64(script).as_str()));
    }

    #[cfg(unix)]
    #[test]
    fn unix_bash_inline_preserves_multiline_script() {
        let script = "if true; then\n  echo hi\nfi";
        let cfg = test_service_config(ShellKind::Bash, script);
        let spec = build_launch_spec(&cfg, script).expect("spec");
        assert_eq!(spec.args, vec!["-c".to_owned(), script.to_owned()]);
    }
}
