//! Windows portable updates. The verified ZIP, not the current contents of
//! the installation folder, decides what may be installed. Only a fixed
//! in-memory script runs after the relay exits; no third program is shipped.
use super::{
    exclusive, extract, plain_or_absent, root, version, Format, Prepared, DESKTOP, DOCS, HEADLESS,
    RUN, UPDATE, VERSION,
};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::digest;
use serde_json::{json, Value};
use std::{
    fs,
    io::{Cursor, Read},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const SWITCH: &str = include_str!("switch.ps1");

fn versioned(name: &str, version: &str) -> String {
    format!("{}-{version}.exe", name.trim_end_matches(".exe"))
}

// Rust's canonical paths use the NT extended prefix; Windows PowerShell
// 5.1 and WScript.Shell expect DOS paths. Don't silently mangle Unicode.
fn shell_path(path: &Path) -> Result<String> {
    let path = path.to_str().context("Путь программы не в Unicode")?;
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        return Ok(format!(r"\\{unc}"));
    }
    Ok(path.strip_prefix(r"\\?\").unwrap_or(path).to_owned())
}

// After a single-component release the companion can be older. Never
// choose between multiple installations or sweep files by wildcard.
fn installed(dir: &Path, name: &str, target: &str) -> Result<Option<String>> {
    let prefix = format!("{}-", name.trim_end_matches(".exe"));
    let target = version(target)?;
    let mut found = None;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Ok(file) = entry.file_name().into_string() else {
            continue;
        };
        if !file.eq_ignore_ascii_case(name) {
            let lower = file.to_ascii_lowercase();
            let Some(v) = lower
                .strip_prefix(&prefix)
                .and_then(|s| s.strip_suffix(".exe"))
            else {
                continue;
            };
            let Ok(old) = version(v) else { continue };
            // An interrupted switch may already have populated the destination.
            if old == target {
                continue;
            }
            ensure!(old < target, "Обнаружена более новая версия {file}");
        }
        ensure!(
            found.is_none(),
            "Две копии {name} в одной папке. Оставьте одну перед обновлением"
        );
        ensure!(plain_or_absent(&entry.path())?, "Файл {file} исчез");
        found = Some(file);
    }
    Ok(found)
}

// Compute digests from the verified bytes, not from disk. The shell checks
// again at the actual point of use, including a retry after power loss.
fn plan(p: &Prepared, dir: &Path, stage: &Path, desktop: Option<bool>) -> Result<Value> {
    let mut zip = zip::ZipArchive::new(Cursor::new(&p.data))?;
    let mut files = Vec::new();
    let mut executable = None;
    let caller = if desktop.is_some() { DESKTOP } else { HEADLESS };
    let mut buffer = vec![0; 65536];
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name().to_owned();
        let (old, dest) = if DOCS.contains(&name.as_str()) {
            (None, name.clone())
        } else {
            ensure!(name == DESKTOP || name == HEADLESS, "Неизвестный EXE");
            let Some(old) = installed(dir, &name, &p.version)? else {
                continue;
            };
            if name == caller {
                ensure!(
                    old.eq_ignore_ascii_case(caller)
                        || old.eq_ignore_ascii_case(&versioned(caller, VERSION)),
                    "Имя EXE не соответствует версии"
                );
                executable = Some(old.clone());
            }
            (Some(old), versioned(&name, &p.version))
        };
        plain_or_absent(&dir.join(&dest))?;
        let mut hash = digest::Context::new(&digest::SHA256);
        loop {
            let n = entry.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
        }
        files.push(
            json!({"src":name, "dest":dest, "old":old, "hash":STANDARD.encode(hash.finish())}),
        );
    }
    let executable = executable.context("В поставке нет нужного EXE или файл переименован")?;
    ensure!(
        dir.join(&executable).canonicalize()? == std::env::current_exe()?.canonicalize()?,
        "Для обновления верните программе исходное имя"
    );
    Ok(json!({
        "dir":shell_path(dir)?, "stage":shell_path(stage)?, "files":files,
        "exe":executable, "version":p.version, "parent":std::process::id(),
        "mode":match desktop {Some(true)=>"--start-api", Some(false)=>"--idle-api", None=>"cli"},
        "run":RUN, "update":UPDATE,
    }))
}

fn encoded_script() -> String {
    // -EncodedCommand is UTF-16LE. No filenames or other data become code.
    STANDARD.encode(
        SWITCH
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    )
}

pub(super) fn handoff(p: Prepared, desktop: Option<bool>) -> Result<()> {
    ensure!(p.target.format == Format::Windows, "Expected Windows ZIP");
    let dir = root()?;
    if desktop.is_none() {
        drop(exclusive(&dir, RUN)?);
    }
    let stage = extract(&dir, &p.target, &p.version, &p.data)?;
    let args = plan(&p, &dir, stage.path(), desktop)?;
    let shell = PathBuf::from(std::env::var_os("SystemRoot").context("Нет SystemRoot")?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    ensure!(shell.is_absolute(), "Неверный путь к PowerShell");
    let mut cmd = Command::new(shell);
    if desktop.is_none() {
        // Only a Desktop handoff needs to restore the running API environment.
        cmd.env_remove("PRAXIS_VOICE_KEY");
    }
    let mut child = cmd
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
        ])
        .arg(encoded_script())
        .env("RELAY_SWITCH", args.to_string())
        .env_remove("RELAY_UPDATE_READY")
        .env_remove("RELAY_UPDATE_RESULT")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000 | 0x0000_0200) // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
        .spawn()
        .context("Не удалось запустить Windows PowerShell")?;
    drop(p); // transfer the installation lock to the shell

    // Don't close the GUI if PowerShell cannot start or take the update lock.
    // CLI, unlike Desktop, owns no running lease and waits for the real result.
    let start = Instant::now();
    let ack = stage.path().join("accepted");
    loop {
        if ack.is_file() {
            let _ = stage.keep(); // shell owns cleanup after this process exits
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            let error = fs::read_to_string(stage.path().join("error"))
                .unwrap_or_else(|_| format!("Windows PowerShell: {status}"));
            if stage.path().join("recovery").exists()
                || DOCS
                    .iter()
                    .any(|name| stage.path().join(format!("{name}.old")).exists())
            {
                bail!("{error}. Резервные файлы: {}", stage.keep().display());
            }
            bail!("Обновление не установлено. {error}");
        }
        if desktop.is_some() && start.elapsed() > Duration::from_secs(30) {
            // No switch can begin while this desktop process is alive.
            child.kill()?;
            child.wait()?;
            bail!("Windows PowerShell не подтвердил запуск");
        }
        if start.elapsed() > Duration::from_secs(180) {
            // The CLI cannot discard a staging directory during a live switch.
            bail!(
                "Установка ещё не подтверждена. Проверьте папку {}",
                stage.keep().display()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_fits_windows_command_line_and_handles_unicode() {
        assert!(encoded_script().len() < 32_000);
        assert_eq!(
            shell_path(Path::new(r"\\?\C:\Путь [1]")).unwrap(),
            r"C:\Путь [1]"
        );
        assert_eq!(
            shell_path(Path::new(r"\\?\UNC\host\share")).unwrap(),
            r"\\host\share"
        );
    }

    #[test]
    fn only_a_single_matching_old_installation_is_retired() {
        let dir = tempfile::tempdir().unwrap();
        let old = versioned(DESKTOP, "1.6.0");
        fs::write(dir.path().join(&old), "desktop").unwrap();
        fs::write(dir.path().join(versioned(DESKTOP, "1.7.0")), "retry").unwrap();
        fs::write(
            dir.path().join("praxis-relay-headless-backup.exe"),
            "not ours",
        )
        .unwrap();
        assert_eq!(installed(dir.path(), DESKTOP, "1.7.0").unwrap(), Some(old));
        assert_eq!(installed(dir.path(), HEADLESS, "1.7.0").unwrap(), None);
        let other = versioned(HEADLESS, "1.6.1");
        fs::write(dir.path().join(&other), "headless").unwrap();
        assert_eq!(
            installed(dir.path(), HEADLESS, "1.7.0").unwrap(),
            Some(other)
        );
        fs::write(dir.path().join(DESKTOP), "legacy").unwrap();
        assert!(installed(dir.path(), DESKTOP, "1.7.0").is_err());
    }
}
