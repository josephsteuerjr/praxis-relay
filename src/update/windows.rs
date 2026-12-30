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
    io::{Cursor, Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const SWITCH: &str = concat!(
    include_str!("shortcut.ps1"),
    "\n",
    include_str!("switch.ps1")
);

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

// A locked old image or an interruption after moving the links can leave
// several generations. Only the exact peer of the caller wins a tie. A
// unique older companion is valid after a single-component release.
fn companion(dir: &Path, name: &str, target: &str, legacy: bool) -> Result<Option<String>> {
    let prefix = format!("{}-", name.trim_end_matches(".exe"));
    let peer = if legacy {
        name.to_owned()
    } else {
        versioned(name, VERSION)
    };
    let target = version(target)?;
    let mut found = Vec::new();
    let mut retry = None;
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
                retry = Some(file);
                continue;
            }
            ensure!(old < target, "Обнаружена более новая версия {file}");
        }
        found.push(file);
    }
    let selected = match found.len() {
        0 => retry,
        1 => found.pop(),
        _ => Some(
            found
                .into_iter()
                .find(|f| f.eq_ignore_ascii_case(&peer))
                .context("Несколько копий второго компонента. Оставьте одну перед обновлением")?,
        ),
    };
    if let Some(file) = &selected {
        ensure!(plain_or_absent(&dir.join(file))?, "Файл {file} исчез");
    }
    Ok(selected)
}

const PASSPORT: &str = "BUILD-PASSPORT.json";

fn record(name: &str, mut input: impl Read) -> Result<Value> {
    let mut buffer = vec![0; 65536];
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut bytes = 0u64;
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        hash.update(&buffer[..n]);
    }
    let hex: String = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(json!({"name":name, "bytes":bytes, "sha256":hex}))
}

// Only known names from the application are ever joined to dir. An unrelated
// passport in a shared folder is not authority to replace README, LICENSE etc.
fn unchanged(dir: &Path, rows: &[Value], name: &str) -> Result<Option<Value>> {
    let path = dir.join(name);
    let Some(row) = rows.iter().find(|r| r["name"] == name) else {
        return Ok(None);
    };
    if !plain_or_absent(&path)? || row["bytes"] != path.metadata()?.len() {
        return Ok(None);
    }
    let actual = record(name, fs::File::open(path)?)?;
    Ok((actual["sha256"] == row["sha256"]).then_some(actual))
}

fn managed(dir: &Path, programs: &[String], target: &str) -> Result<Option<(Value, Value)>> {
    let path = dir.join(PASSPORT);
    if !plain_or_absent(&path)? || path.metadata()?.len() > super::MAX_MANIFEST as u64 {
        return Ok(None);
    }
    let data = fs::read(path)?;
    let Ok(doc) = serde_json::from_slice::<Value>(&data) else {
        return Ok(None);
    };
    let (Some(rows), Some(v)) = (doc["files"].as_array(), doc["version"].as_str()) else {
        return Ok(None);
    };
    if doc["target"] == "x86_64-pc-windows-msvc" {
        for name in programs {
            if unchanged(dir, rows, name)?.is_some() {
                ensure!(
                    version(v)? <= version(target)?,
                    "Уже установлена более новая версия"
                );
                return Ok(Some((doc, record(PASSPORT, &data[..])?)));
            }
        }
    }
    Ok(None)
}

// A release may update only the other executable. The unchanged program
// must not keep offering that release after a successful managed update.
pub(super) fn companion_updated(current: &Path, target: &str) -> Result<bool> {
    let Some(dir) = current.parent() else {
        return Ok(false);
    };
    let Some(name) = current.file_name().and_then(|n| n.to_str()) else {
        return Ok(false);
    };
    let other = if name.eq_ignore_ascii_case(DESKTOP)
        || name.eq_ignore_ascii_case(&versioned(DESKTOP, VERSION))
    {
        HEADLESS
    } else {
        DESKTOP
    };
    let peer = versioned(other, target);
    if !dir.join(&peer).is_file() {
        return Ok(false);
    }
    let Some((doc, _)) = managed(dir, &[name.to_owned()], target)? else {
        return Ok(false);
    };
    Ok(doc["version"] == target
        && unchanged(dir, doc["files"].as_array().unwrap(), &peer)?.is_some())
}

// Derive new checksums from the verified ZIP, not the staging directory.
// The shell rechecks them at use, including a retry after power loss.
fn plan(
    p: &Prepared,
    dir: &Path,
    stage: &Path,
    desktop: Option<bool>,
    current: &Path,
) -> Result<Value> {
    let mut zip = zip::ZipArchive::new(Cursor::new(&p.data))?;
    let mut files = Vec::new();
    let mut programs = Vec::new();
    let mut inventory = Vec::new();
    let caller = if desktop.is_some() { DESKTOP } else { HEADLESS };
    let executable = current
        .file_name()
        .and_then(|n| n.to_str())
        .context("Нет имени EXE")?;
    let legacy = executable.eq_ignore_ascii_case(caller);
    ensure!(
        (legacy || executable.eq_ignore_ascii_case(&versioned(caller, VERSION)))
            && plain_or_absent(&dir.join(executable))?
            && dir.join(executable).canonicalize()? == current,
        "Для обновления верните программе исходное имя"
    );
    let mut ready = VERSION;
    let mut retained = None;
    for name in [DESKTOP, HEADLESS] {
        let old = if name == caller {
            executable.to_owned()
        } else {
            let Some(other) = companion(dir, name, &p.version, legacy)? else {
                continue;
            };
            other
        };
        programs.push(old.clone());
        if !zip.file_names().any(|f| f == name) {
            let row = record(&old, fs::File::open(dir.join(&old))?)?;
            retained = Some(row.clone());
            inventory.push(row);
            continue;
        }
        let dest = versioned(name, &p.version);
        plain_or_absent(&dir.join(&dest))?;
        let row = record(&dest, zip.by_name(name)?)?;
        files.push(json!({"src":name, "dest":dest, "old":old, "hash":row["sha256"]}));
        programs.push(dest);
        inventory.push(row);
        if name == caller {
            ready = &p.version;
        }
    }
    ensure!(
        !files.is_empty(),
        "В поставке нет установленного компонента"
    );

    if let Some((previous, before)) = managed(dir, &programs, &p.version)? {
        let rows = previous["files"].as_array().unwrap();
        for &name in DOCS {
            if name == PASSPORT {
                continue;
            }
            let Some(old) = unchanged(dir, rows, name)? else {
                continue;
            };
            let row = record(name, zip.by_name(name)?)?;
            files.push(
                json!({"src":name, "dest":name, "before":old["sha256"], "hash":row["sha256"]}),
            );
            inventory.push(row);
        }
        // The compatibility ZIP names unversioned EXEs and may contain more
        // components than this installation. Never adopt user-edited docs.
        let mut passport: Value = serde_json::from_reader(zip.by_name(PASSPORT)?)?;
        passport["files"] = Value::Array(inventory);
        let data = serde_json::to_vec_pretty(&passport)?;
        let mut out = fs::File::create_new(stage.join("installed.json"))?;
        out.write_all(&data)?;
        out.sync_all()?;
        let row = record(PASSPORT, &data[..])?;
        files.push(json!({"src":"installed.json", "dest":PASSPORT, "before":before["sha256"], "hash":row["sha256"]}));
    }
    Ok(json!({
        "dir":shell_path(dir)?, "stage":shell_path(stage)?, "files":files,
        "exe":executable, "version":p.version, "ready":ready, "retained":retained, "parent":std::process::id(),
        "mode":match desktop {Some(true)=>"--start-api", Some(false)=>"--idle-api", None=>"cli"},
        "run":RUN, "update":UPDATE,
    }))
}

fn encoded_script() -> String {
    // -EncodedCommand is UTF-16LE. No filenames or other data become code.
    STANDARD.encode(
        SWITCH
            .lines()
            .map(str::trim)
            .filter(|s| !s.starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n")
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
    let args = plan(
        &p,
        &dir,
        stage.path(),
        desktop,
        &std::env::current_exe()?.canonicalize()?,
    )?;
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
    fn a_unique_mixed_companion_is_valid_but_ambiguous_peers_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let old = versioned(DESKTOP, "0.1.0");
        fs::write(dir.path().join(&old), "desktop").unwrap();
        fs::write(dir.path().join(versioned(DESKTOP, "1.7.0")), "retry").unwrap();
        fs::write(
            dir.path().join("praxis-relay-headless-backup.exe"),
            "not ours",
        )
        .unwrap();
        assert_eq!(
            companion(dir.path(), DESKTOP, "1.7.0", false).unwrap(),
            Some(old)
        );
        assert_eq!(
            companion(dir.path(), HEADLESS, "1.7.0", false).unwrap(),
            None
        );
        let other = versioned(HEADLESS, "1.6.1");
        fs::write(dir.path().join(&other), "headless").unwrap();
        assert_eq!(
            companion(dir.path(), HEADLESS, "1.7.0", false).unwrap(),
            Some(other)
        );
        fs::write(dir.path().join(DESKTOP), "legacy").unwrap();
        assert!(companion(dir.path(), DESKTOP, "1.7.0", false).is_err());
    }

    const NEXT: &str = "999.0.0";

    fn prepare(dir: &Path, caller: &str, delivery: &[&str]) -> Result<(Value, Option<Value>)> {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for &name in DOCS.iter().chain(delivery) {
            archive.start_file(name, zip::write::SimpleFileOptions::default())?;
            if name == PASSPORT {
                archive.write_all(
                    json!({"version":NEXT,"target":"x86_64-pc-windows-msvc"})
                        .to_string()
                        .as_bytes(),
                )?;
            } else {
                archive.write_all(b"new")?;
            }
        }
        let p = Prepared {
            _lock: exclusive(dir, UPDATE)?,
            target: super::super::Target {
                os_arch: "windows-x64",
                format: Format::Windows,
            },
            data: archive.finish()?.into_inner(),
            version: NEXT.into(),
        };
        let stage = extract(dir, &p.target, NEXT, &p.data)?;
        let current = dir.join(versioned(caller, VERSION)).canonicalize()?;
        let args = plan(
            &p,
            dir,
            stage.path(),
            (caller == DESKTOP).then_some(true),
            &current,
        )?;
        let staged = stage.path().join("installed.json");
        let passport = if staged.exists() {
            Some(serde_json::from_slice(&fs::read(staged)?)?)
        } else {
            None
        };
        Ok((args, passport))
    }

    #[test]
    fn retry_retires_only_the_running_generation_and_leaves_unmanaged_docs_alone() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        for name in [DESKTOP, HEADLESS] {
            for v in ["0.1.0", VERSION, NEXT] {
                fs::write(dir.join(versioned(name, v)), "new").unwrap();
            }
        }
        fs::write(dir.join("README.md"), "not ours").unwrap();
        let (args, passport) = prepare(dir, DESKTOP, &[DESKTOP, HEADLESS]).unwrap();
        assert!(passport.is_none());
        assert_eq!(args["ready"], NEXT);
        let files = args["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        for (file, name) in files.iter().zip([DESKTOP, HEADLESS]) {
            assert_eq!(file["old"], versioned(name, VERSION));
            assert_eq!(file["dest"], versioned(name, NEXT));
        }
    }

    #[test]
    fn update_from_either_component_preserves_the_other_and_only_adopts_pristine_docs() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let mut rows = Vec::new();
        for name in [
            versioned(DESKTOP, VERSION),
            versioned(HEADLESS, VERSION),
            "NOTICE".into(),
            "README.md".into(),
        ] {
            fs::write(dir.join(&name), "old").unwrap();
            rows.push(record(&name, &b"old"[..]).unwrap());
        }
        fs::write(dir.join("README.md"), "own").unwrap(); // same length, different hash
        fs::write(
            dir.join(PASSPORT),
            json!({"version":VERSION, "target":"x86_64-pc-windows-msvc", "files":rows}).to_string(),
        )
        .unwrap();
        for (caller, delivery) in [(DESKTOP, HEADLESS), (HEADLESS, DESKTOP)] {
            let (args, passport) = prepare(dir, caller, &[delivery]).unwrap();
            let keep = versioned(caller, VERSION);
            let next = versioned(delivery, NEXT);
            assert_eq!(args["ready"], VERSION);
            assert_eq!(args["exe"], keep);
            assert_eq!(args["retained"]["name"], keep);
            let files = args["files"].as_array().unwrap();
            assert_eq!(files.len(), 3);
            assert_eq!(files[0]["old"], versioned(delivery, VERSION));
            assert_eq!(files[1]["dest"], "NOTICE");
            assert_eq!(files[2]["dest"], PASSPORT);
            let passport = passport.unwrap();
            let rows = passport["files"].as_array().unwrap();
            assert_eq!(rows.len(), 3);
            assert!(rows.contains(&record(&keep, &b"old"[..]).unwrap()));
            assert!(rows.contains(&record(&next, &b"new"[..]).unwrap()));
            assert!(rows.contains(&record("NOTICE", &b"new"[..]).unwrap()));
        }
        fs::remove_file(dir.join(versioned(HEADLESS, VERSION))).unwrap();
        assert!(prepare(dir, DESKTOP, &[HEADLESS]).is_err());
        let (_, passport) = prepare(dir, DESKTOP, &[DESKTOP, HEADLESS]).unwrap();
        assert_eq!(passport.unwrap()["files"].as_array().unwrap().len(), 2);
    }
}
