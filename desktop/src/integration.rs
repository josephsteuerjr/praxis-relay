//! Per-user desktop integration. The OS entry, not a second settings flag, is
//! the source of truth. No profile, token or transient command-line switches
//! are copied to it: a login honors the saved API and tray preferences.
use serde_json::{json, Value};
use std::{env, io, path::Path, process::Command};

#[derive(Debug, PartialEq, Eq)]
enum Entry {
    Missing,
    Current,
    Other,
    Unsupported(&'static str),
}
const OCCUPIED: Entry = Entry::Unsupported("Запись автозапуска занята. Проверьте её в системе.");

impl Entry {
    fn status(&self) -> Value {
        let message = match self {
            Self::Missing => "Автозапуск выключен.",
            Self::Current => "Реле откроется при входе в систему.",
            Self::Other => "Автозапуск указывает на другую копию реле. Привязать к этой?",
            Self::Unsupported(reason) => *reason,
        };
        json!({"enabled": self == &Self::Current, "misplaced": self == &Self::Other,
               "supported": !matches!(self, Self::Unsupported(_)), "message": message})
    }
}

pub fn autostart(action: &str) -> Result<Value, String> {
    if !matches!(action, "status" | "enable" | "disable" | "repair") {
        return Err("Неизвестное действие автозапуска".into());
    }
    if env::var_os("RELAY_AUTH_DIR").is_some_and(|s| !s.is_empty())
        || env::var("RELAY_LOCAL").is_ok_and(|s| !matches!(s.trim(), "" | "0"))
    {
        return Ok(
            Entry::Unsupported("Автозапуск доступен только для стандартного профиля.").status(),
        );
    }
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    env::current_exe()
        .and_then(|exe| login(&exe, action))
        .map(|entry| entry.status())
        .map_err(|e| format!("Не удалось проверить автозапуск: {e}"))
}

fn run(cmd: &mut Command) -> io::Result<String> {
    let out = cmd
        .env_remove("PRAXIS_VOICE_KEY")
        .env_remove("RELAY_API_KEY")
        .env_remove("RELAY_CLIENT_KEY")
        .output()?;
    if !out.status.success() {
        #[cfg(test)]
        eprintln!("{}", String::from_utf8_lossy(&out.stderr));
        return Err(io::Error::other(format!(
            "Системная команда: {}",
            out.status
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[cfg(windows)]
fn powershell() -> io::Result<Command> {
    use std::os::windows::process::CommandExt;
    let system = env::var_os("SystemRoot").ok_or_else(|| io::Error::other("Нет SystemRoot"))?;
    let mut cmd =
        Command::new(Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    cmd.creation_flags(0x08000000) // CREATE_NO_WINDOW
        .args(["-NoProfile", "-NonInteractive", "-Command"]);
    Ok(cmd)
}

#[cfg(windows)]
fn login(exe: &Path, action: &str) -> io::Result<Entry> {
    shortcut(exe, action, None)
}

#[cfg(windows)]
fn shortcut(exe: &Path, action: &str, test_dir: Option<&Path>) -> io::Result<Entry> {
    let mut cmd = powershell()?;
    let folder = if let Some(dir) = test_dir {
        cmd.env("RELAY_TEST_LINK_DIR", dir);
        "$env:RELAY_TEST_LINK_DIR"
    } else {
        "([Environment]::GetFolderPath('Startup', 'DoNotVerify'))"
    };
    // Only the two constant folder expressions above become code. Even paths
    // containing quotes, dollar signs or non-ASCII text travel as data.
    let script = include_str!("integration/startup.ps1");
    let links = include_str!("../../src/update/shortcut.ps1");
    let state = run(cmd
        // The shell expands DOS aliases (e.g. RUNNER~1) when it stores the target.
        .env("RELAY_LOGIN_EXE", exe.canonicalize()?)
        .env("RELAY_LOGIN_ACTION", action)
        .arg(format!(
            "{links}\n& {{\n{script}\n}} {folder} $env:RELAY_LOGIN_EXE $env:RELAY_LOGIN_ACTION"
        )))?;
    match state.as_str() {
        "current" => Ok(Entry::Current),
        "missing" => Ok(Entry::Missing),
        "other" => Ok(Entry::Other),
        "occupied" => Ok(OCCUPIED),
        "unsupported" => Ok(Entry::Unsupported(
            "Используйте исходное имя EXE из архива реле.",
        )),
        _ => Err(io::Error::other("Не удалось прочитать ярлык")),
    }
}

#[cfg(unix)]
fn home() -> io::Result<std::path::PathBuf> {
    env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("Не найдена домашняя папка"))
}

#[cfg(target_os = "linux")]
fn login(exe: &Path, action: &str) -> io::Result<Entry> {
    if exe != Path::new("/usr/bin/praxis-relay-desktop") {
        return Ok(Entry::Unsupported("Установите реле из DEB или RPM."));
    }
    let dir = match env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from) {
        Some(p) if p.is_absolute() => p,
        _ => home()?.join(".config"),
    };
    let file = dir.join("autostart/app.praxis.relay.desktop");
    // The install path is stable across package upgrades; no shell quoting or
    // desktop-entry field codes from a user-controlled path.
    let entry = "[Desktop Entry]\nType=Application\nName=Praxis Relay\nExec=/usr/bin/praxis-relay-desktop\nTryExec=/usr/bin/praxis-relay-desktop\nIcon=app.praxis.relay\nTerminal=false\n";
    registration(&file, entry, None, action)
}

#[cfg(target_os = "macos")]
fn login(exe: &Path, action: &str) -> io::Result<Entry> {
    let home = home()?;
    let app = "Applications/praxis-relay.app/Contents/MacOS/praxis-relay-desktop";
    let system = Path::new("/").join(app);
    let user = home.join(app);
    let other = if exe == system {
        &user
    } else if exe == user {
        &system
    } else {
        return Ok(Entry::Unsupported(
            "Перенесите praxis-relay.app в папку «Программы».",
        ));
    };
    let file = home.join("Library/LaunchAgents/app.praxis.relay.plist");
    registration(&file, &plist(exe)?, Some(&plist(other)?), action)
}

#[cfg(target_os = "macos")]
fn plist(exe: &Path) -> io::Result<String> {
    let path = exe
        .to_str()
        .ok_or_else(|| io::Error::other("Недопустимый путь приложения"))?
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>app.praxis.relay</string>
<key>ProgramArguments</key><array><string>{path}</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
    ))
}

#[cfg(unix)]
fn registration(
    file: &Path,
    current: &str,
    other: Option<&str>,
    action: &str,
) -> io::Result<Entry> {
    use std::{fs, io::Write};
    // Refuse to replace an edited entry (including an OS-level opt-out), a
    // link, or another app's file, even when the name matches ours.
    let read = || -> io::Result<Entry> {
        match fs::symlink_metadata(file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Entry::Missing),
            Err(e) => return Err(e),
            Ok(m) if !m.is_file() || m.len() > 16384 => return Ok(OCCUPIED),
            _ => {}
        }
        let data = fs::read(file)?;
        Ok(if data == current.as_bytes() {
            Entry::Current
        } else if other.is_some_and(|s| data == s.as_bytes()) {
            Entry::Other
        } else {
            OCCUPIED
        })
    };
    match (action, read()?) {
        ("disable", Entry::Current) => fs::remove_file(file)?,
        ("enable", Entry::Missing) | ("repair", Entry::Other) => {
            fs::create_dir_all(file.parent().unwrap())?;
            let stage = file.with_extension(format!("{}.tmp", std::process::id()));
            let mut out = fs::File::create_new(&stage)?;
            let result = (|| {
                out.write_all(current.as_bytes())?;
                out.sync_all()?;
                if action == "enable" {
                    fs::hard_link(&stage, file) // create only; never clobber
                } else if read()? == Entry::Other {
                    fs::rename(&stage, file)
                } else {
                    Err(io::Error::other("Запись автозапуска изменилась"))
                }
            })();
            let _ = fs::remove_file(stage);
            result?;
        }
        (_, entry) => return Ok(entry),
    }
    read()
}

/// Best effort: submitting a notice to the shell does not establish that it
/// was displayed (Do Not Disturb, denied permissions, no notification host).
pub fn notify(version: &str) -> Result<(), String> {
    let body = format!("Доступна версия {version}. Подробности — в окне реле.");
    send_notice(&body).map_err(|e| format!("Не удалось отправить уведомление: {e}"))
}

#[cfg(target_os = "linux")]
fn send_notice(body: &str) -> io::Result<()> {
    run(Command::new("/usr/bin/gdbus").args([
        "call",
        "--session",
        "--timeout",
        "5",
        "--dest",
        "org.freedesktop.Notifications",
        "--object-path",
        "/org/freedesktop/Notifications",
        "--method",
        "org.freedesktop.Notifications.Notify",
        "Praxis Relay",
        "0",
        "app.praxis.relay",
        "Praxis Relay",
        body,
        "[]",
        "{'suppress-sound': <true>}",
        "8000",
    ]))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn send_notice(body: &str) -> io::Result<()> {
    run(Command::new("/usr/bin/osascript").args([
        "-e",
        "on run argv",
        "-e",
        "display notification (item 1 of argv) with title \"Praxis Relay\"",
        "-e",
        "end run",
        body,
    ]))?;
    Ok(())
}

#[cfg(windows)]
fn send_notice(body: &str) -> io::Result<()> {
    // Portable builds have no registered toast identity, and Tauri owns its
    // private tray HWND and ID. Keep the balloon's icon alive on this worker.
    run(powershell()?.env("RELAY_NOTICE", body).arg(r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$icon = New-Object System.Windows.Forms.NotifyIcon
try {
    $icon.Icon = [System.Drawing.SystemIcons]::Information
    $icon.Text = 'Praxis Relay'
    $icon.Visible = $true
    $icon.ShowBalloonTip(8000, 'Praxis Relay', $env:RELAY_NOTICE, [System.Windows.Forms.ToolTipIcon]::Info)
    Start-Sleep -Seconds 8
} finally {
    $icon.Dispose()
}"#))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_explicit_repair_can_switch_installations() {
        let root = env::temp_dir().join(format!("relay 'тест' $& {}", std::process::id()));
        fs::create_dir(&root).unwrap();
        #[cfg(windows)]
        let (file, change) = {
            let exe = root.join("praxis-relay-desktop-1.6.0.exe");
            let old = root.join("praxis-relay-desktop.exe");
            fs::File::create_new(&exe).unwrap();
            fs::File::create_new(&old).unwrap();
            let dir = root.clone();
            let action = move |moved: bool, action: &str| {
                shortcut(if moved { &exe } else { &old }, action, Some(&dir))
                    .unwrap_or_else(|e| panic!("shortcut {action}, moved={moved}: {e}"))
            };
            (root.join("Praxis Relay.lnk"), action)
        };
        #[cfg(unix)]
        let file = root.join("test-entry");
        #[cfg(unix)]
        let change = |moved: bool, action: &str| {
            let (now, before) = if moved {
                ("new", "old")
            } else {
                ("old", "new")
            };
            registration(&file, now, Some(before), action).unwrap()
        };
        assert_eq!(change(false, "status"), Entry::Missing);
        assert_eq!(change(false, "repair"), Entry::Missing);
        assert!(!file.exists());
        assert_eq!(change(false, "enable"), Entry::Current);
        let old = fs::read(&file).unwrap();
        for action in ["status", "enable", "disable"] {
            assert_eq!(change(true, action), Entry::Other);
            assert_eq!(fs::read(&file).unwrap(), old);
        }
        assert_eq!(change(true, "repair"), Entry::Current);
        assert_eq!(change(true, "status"), Entry::Current);
        assert_eq!(change(true, "disable"), Entry::Missing);
        assert!(!file.exists());
        fs::create_dir(&file).unwrap();
        assert_eq!(change(true, "enable"), OCCUPIED);
        assert!(file.is_dir());
        #[cfg(windows)]
        {
            fs::remove_dir(&file).unwrap();
            // A valid but unrelated shortcut with the very same display name.
            run(powershell().unwrap().env("RELAY_TEST_LINK", &file).arg(
                concat!(include_str!("../../src/update/shortcut.ps1"), "\n$ErrorActionPreference = 'Stop'; $l = [RelayLink]::new($env:RELAY_TEST_LINK,$false); $l.TargetPath = [Environment]::SystemDirectory; $l.Save()"),
            )).unwrap();
            let foreign = fs::read(&file).unwrap();
            assert_eq!(change(true, "repair"), OCCUPIED);
            assert_eq!(change(true, "disable"), OCCUPIED);
            assert_eq!(fs::read(&file).unwrap(), foreign);
        }
        #[cfg(unix)]
        {
            fs::remove_dir(&file).unwrap();
            fs::write(&file, "unrelated").unwrap();
            assert_eq!(change(true, "repair"), OCCUPIED);
            assert_eq!(fs::read_to_string(&file).unwrap(), "unrelated");
            fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink("missing", &file).unwrap();
            assert_eq!(change(true, "enable"), OCCUPIED);
            assert!(file.is_symlink());
        }
        fs::remove_dir_all(&root).unwrap();
    }
}
