//! One native updater for the tray, the window and the timer. Closing or
//! suspending the webview cannot schedule, cancel or approve an installation.
use crate::{integration, platform};
use praxis_relay::{service::Relay, settings::Settings, update};
use serde_json::{json, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{async_runtime, image::Image, menu::MenuItem, AppHandle, Emitter, Manager};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    Background,
    Check,
    Download,
    Install,
    Later,
}

impl Action {
    fn enabled(self, prefs: &Settings) -> bool {
        self != Self::Background || prefs.auto_check_updates
    }
}

#[derive(Default, Clone)]
struct View {
    revision: u64,
    message: String,
    version: Option<String>,
    notes: String,
    portable: bool,
    ready: bool,
    deferred: bool,
    error: bool,
    active: Option<Action>,
}

impl View {
    fn payload(&self) -> Value {
        json!({"message":self.message, "version":self.version, "notes":self.notes,
            "portable":self.portable, "ready":self.ready, "deferred":self.deferred,
            "busy":self.active.is_some(), "error":self.error, "revision":self.revision})
    }

    // Called with the view locked. A stale click must never confirm a newer
    // release, or turn the CLI's empty-string wildcard into an approval.
    fn begin(&mut self, action: Action, version: Option<&str>) -> Result<(), String> {
        if self.active.is_some() {
            return Err("Проверка или обновление уже выполняется.".into());
        }
        if !matches!(action, Action::Check | Action::Background)
            && (version.is_none_or(str::is_empty) || version != self.version.as_deref())
        {
            return Err("Проверьте версию обновления заново.".into());
        }
        self.active = Some(action);
        self.revision += 1;
        self.error = false;
        self.message = match action {
            Action::Later => "Откладываю обновление…",
            _ => "Проверяю выпуск…",
        }
        .into();
        Ok(())
    }

    fn available(&mut self, profile: &Path, version: &str, notes: String, portable: bool) {
        self.ready &= self.version.as_deref() == Some(version) && self.portable == portable;
        self.deferred =
            self.active == Some(Action::Background) && marker(profile, version, "later").exists();
        self.version = Some(version.into());
        self.notes = notes;
        self.portable = portable;
        self.message = if self.deferred {
            format!("Обновление до {version} отложено.")
        } else if self.ready {
            format!("Версия {version} скачана и проверена.")
        } else {
            format!("Доступна версия {version}.")
        };
    }

    fn defer(&mut self, profile: &Path) -> Result<(), String> {
        let version = self
            .version
            .as_deref()
            .ok_or("Нет доступного обновления.")?;
        claim(&marker(profile, version, "later"))?;
        self.revision += 1;
        self.deferred = true;
        self.message = format!("Обновление до {version} отложено.");
        Ok(())
    }

    fn finish(&mut self, result: Result<(), String>) {
        if let Err(error) = result {
            self.message = format!("Не удалось завершить действие. {error}");
            self.error = true;
        }
        self.active = None;
    }
}

// Marker names use only stable numeric versions returned by verified fetch(),
// never a raw IPC argument. Create-only markers preserve decisions across
// restarts and channel rollbacks without modifying settings.json.
fn marker(profile: &Path, version: &str, kind: &str) -> PathBuf {
    profile.join(format!(".update-{version}.{kind}"))
}

fn claim(path: &Path) -> Result<bool, String> {
    match fs::File::create_new(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(format!("Не удалось сохранить выбор для обновления: {e}")),
    }
}

fn notify_once(path: &Path, send: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    if claim(path)? {
        if let Err(error) = send() {
            // A known delivery failure can be retried on the next scheduled check.
            fs::remove_file(path).map_err(|e| format!("{error}. {e}"))?;
            return Err(error);
        }
    }
    Ok(())
}

pub struct Updates {
    view: Mutex<View>,
    profile: PathBuf,
    shortcut: async_runtime::Mutex<()>,
    pub check: MenuItem<tauri::Wry>,
    pub offer: MenuItem<tauri::Wry>,
    pub details: MenuItem<tauri::Wry>,
}

impl Updates {
    pub fn new(app: &AppHandle, profile: PathBuf) -> tauri::Result<Self> {
        Ok(Self {
            view: Mutex::new(View::default()),
            profile,
            shortcut: async_runtime::Mutex::new(()),
            check: MenuItem::with_id(app, "check", "Проверить обновления", true, None::<&str>)?,
            offer: MenuItem::with_id(app, "update", "Обновить…", false, None::<&str>)?,
            details: MenuItem::with_id(app, "details", "Что нового", false, None::<&str>)?,
        })
    }

    pub async fn autostart(&self, action: String) -> Result<Value, String> {
        let _guard = self.shortcut.lock().await;
        if self.view.lock().unwrap().active == Some(Action::Install) {
            return Err("Дождитесь окончания установки.".into());
        }
        async_runtime::spawn_blocking(move || integration::autostart(&action))
            .await
            .map_err(|e| e.to_string())?
    }

    // Never call a Tauri operation under the view lock: menu operations can
    // hop synchronously to the main thread. A queued paint reads current state.
    fn change(&self, app: &AppHandle, paint: bool, edit: impl FnOnce(&mut View)) -> Value {
        let payload = {
            let mut view = self.view.lock().unwrap();
            edit(&mut view);
            view.revision += 1;
            view.payload()
        };
        Self::publish(app, paint, &payload);
        payload
    }

    fn publish(app: &AppHandle, paint: bool, payload: &Value) {
        let _ = app.emit("update-state", payload);
        if paint {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                let updates = handle.state::<Updates>();
                let view = updates.view.lock().unwrap().clone();
                updates.paint(&handle, &view);
            });
        }
    }

    fn paint(&self, app: &AppHandle, view: &View) {
        let idle = view.active.is_none();
        let _ = self.check.set_enabled(idle);
        let _ = self.offer.set_enabled(idle && view.version.is_some());
        let _ = self.details.set_enabled(view.version.is_some());
        let label = match &view.version {
            Some(v) => format!("Обновить до {v}…"),
            None => "Обновить…".into(),
        };
        let _ = self.offer.set_text(label);
        if let (Some(tray), Some(icon)) = (app.tray_by_id("relay"), app.default_window_icon()) {
            let version = view.version.as_deref().filter(|_| !view.deferred);
            let tooltip = match version {
                Some(v) if view.ready => format!("Praxis Relay · {v} скачана"),
                Some(v) => format!("Praxis Relay · доступна {v}"),
                None => "Praxis Relay".into(),
            };
            let _ = tray.set_tooltip(Some(tooltip));
            let _ = tray.set_icon(Some(if version.is_some() {
                badge(icon)
            } else {
                icon.clone()
            }));
        }
    }

    async fn run(
        &self,
        app: &AppHandle,
        action: Action,
        version: Option<&str>,
    ) -> Result<Value, String> {
        let relay = app.state::<Arc<Relay>>();
        if !action.enabled(&relay.preferences().await) {
            return Ok(self.view.lock().unwrap().payload());
        }
        let initial = {
            let mut view = self.view.lock().unwrap();
            view.begin(action, version)?;
            view.payload()
        };
        Self::publish(app, true, &initial);
        let result = self.perform(app, relay.inner(), action).await;
        // A successful portable handoff owns the next launch. Keep Install
        // active until exit, including while Tauri dispatches the exit event.
        if matches!(result, Ok(true)) {
            app.exit(0);
            return Ok(self.view.lock().unwrap().payload());
        }
        Ok(self.change(app, true, |view| view.finish(result.map(|_| ()))))
    }

    async fn perform(
        &self,
        app: &AppHandle,
        relay: &Arc<Relay>,
        action: Action,
    ) -> Result<bool, String> {
        let report = |message| {
            self.change(app, false, |view| view.message = message);
        };
        let background = action == Action::Background;
        if matches!(action, Action::Background | Action::Check) {
            match update::fetch(None, &report)
                .await
                .map_err(|e| format!("{e:#}"))?
            {
                update::State::Info(message) => {
                    self.no_offer(app, message);
                    return Ok(false);
                }
                update::State::Available(v, notes, portable) => {
                    self.change(app, true, |view| {
                        view.available(&self.profile, &v, notes, portable)
                    });
                }
                update::State::Ready(_) => return Err("Ожидались данные о выпуске.".into()),
            }
            if !background {
                return Ok(false);
            }
        }
        if action == Action::Later {
            self.view.lock().unwrap().defer(&self.profile)?;
            return Ok(false);
        }
        let offer = self.view.lock().unwrap().clone();
        let version = offer.version.ok_or("Нет доступного обновления.")?;
        if background {
            let prefs = relay.preferences().await;
            if should_notify(&prefs, offer.deferred) {
                let path = marker(&self.profile, &version, "notified");
                let v = version.clone();
                // A balloon may keep its own shell alive for several seconds;
                // do not make downloads or the next user action wait for it.
                async_runtime::spawn_blocking(move || {
                    if let Err(error) = notify_once(&path, || integration::notify(&v)) {
                        eprintln!("System notification unavailable: {error}");
                    }
                });
            }
            if !should_download(&prefs, offer.deferred) {
                return Ok(false);
            }
        }
        let still_allowed =
            async { !background || should_download(&relay.preferences().await, offer.deferred) };
        let prepared = match update::fetch_if(Some(&version), &report, still_allowed)
            .await
            .map_err(|e| format!("{e:#}"))?
        {
            update::State::Ready(p) if p.version == version => p,
            update::State::Info(message) => {
                self.no_offer(app, message);
                return Ok(false);
            }
            update::State::Available(v, notes, portable) if background => {
                self.change(app, true, |view| {
                    view.available(&self.profile, &v, notes, portable)
                });
                return Ok(false);
            }
            _ => return Err("Выпуск изменился. Проверьте обновления заново.".into()),
        };
        self.change(app, false, |view| {
            view.ready = true;
            view.message = format!("Версия {version} скачана и проверена.");
        });
        if action != Action::Install {
            // Download only. Drop the archive and its lock; the installer
            // revalidates the signed release and cached bytes on approval.
            return Ok(false);
        }
        if prepared.native() {
            let message = async_runtime::spawn_blocking(move || prepared.package(true))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| format!("{e:#}"))?;
            report(message);
            return Ok(false);
        }
        // Let any in-flight Startup shortcut change settle before the helper
        // inspects it. New changes are refused while Install is active.
        let _guard = self.shortcut.lock().await;
        report("Ожидаю завершения запросов…".into());
        let start = relay
            .drain_for_update()
            .await
            .map_err(|e| format!("{e:#}"))?;
        report("Устанавливаю обновление и перезапускаю окно…".into());
        let handoff = async_runtime::spawn_blocking(move || prepared.handoff(start))
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r.map_err(|e| format!("{e:#}")));
        if let Err(error) = handoff {
            relay
                .cancel_update(start)
                .await
                .map_err(|e| format!("{error}. {e:#}"))?;
            return Err(error);
        }
        Ok(true)
    }

    fn no_offer(&self, app: &AppHandle, message: String) {
        self.change(app, false, |view| {
            *view = View {
                message,
                active: view.active,
                revision: view.revision,
                ..View::default()
            };
        });
    }
}

fn should_notify(prefs: &Settings, deferred: bool) -> bool {
    prefs.auto_check_updates && prefs.notify_updates && !deferred
}
fn should_download(prefs: &Settings, deferred: bool) -> bool {
    prefs.auto_check_updates && prefs.download_updates && !deferred
}

pub async fn command(
    app: &AppHandle,
    action: &str,
    version: Option<&str>,
) -> Result<Value, String> {
    let updates = app.state::<Updates>();
    let action = match action {
        "status" => return Ok(updates.view.lock().unwrap().payload()),
        "check" => Action::Check,
        "download" => Action::Download,
        "later" => Action::Later,
        "install" => Action::Install,
        _ => return Err("Неизвестное действие обновления.".into()),
    };
    updates.run(app, action, version).await
}

pub fn tray_action(app: &AppHandle, action: &str) {
    platform::show(app);
    let _ = app.emit("update-details", action);
    if action == "check" {
        let app = app.clone();
        async_runtime::spawn(async move {
            let _ = command(&app, "check", None).await;
        });
    }
}

pub fn schedule(app: AppHandle) {
    async_runtime::spawn(async move {
        // The first interval tick is immediate. Do not replay missed ticks
        // in a burst after sleep or a long download.
        let mut timer = tokio::time::interval(Duration::from_secs(4 * 60 * 60));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            let _ = app
                .state::<Updates>()
                .run(&app, Action::Background, None)
                .await;
        }
    });
}

// Keep the app's own icon; overlay a contrasting round mark in one corner.
fn badge(icon: &Image<'_>) -> Image<'static> {
    let (w, h) = (icon.width(), icon.height());
    let mut rgba = icon.rgba().to_vec();
    let radius = (w.min(h) / 5).max(1);
    for y in 0..h.min(radius * 2) {
        for x in 0..w.min(radius * 2) {
            let d = x.abs_diff(radius).pow(2) + y.abs_diff(radius).pow(2);
            if d <= radius * radius {
                let i = ((y * w + w - x - 1) * 4) as usize;
                let color = if d * 16 <= 9 * radius * radius {
                    [26, 127, 91, 255]
                } else {
                    [255, 249, 236, 255]
                };
                rgba[i..i + 4].copy_from_slice(&color);
            }
        }
    }
    Image::new_owned(rgba, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_off_is_not_an_opt_out_from_manual_checks() {
        let mut prefs = Settings::default();
        assert!(Action::Background.enabled(&prefs));
        assert!(should_download(&prefs, false) && should_notify(&prefs, false));
        assert!(!should_download(&prefs, true) && !should_notify(&prefs, true));
        prefs.auto_check_updates = false;
        assert!(!Action::Background.enabled(&prefs));
        assert!(!should_download(&prefs, false) && !should_notify(&prefs, false));
        assert!(Action::Check.enabled(&prefs) && Action::Download.enabled(&prefs));
        prefs.auto_check_updates = true;
        prefs.download_updates = false;
        assert!(!should_download(&prefs, false) && should_notify(&prefs, false));
        prefs.download_updates = true;
        prefs.notify_updates = false;
        assert!(should_download(&prefs, false) && !should_notify(&prefs, false));
    }

    #[test]
    fn later_survives_restart_but_manual_check_and_next_version_reveal_the_offer() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = View::default();
        view.begin(Action::Check, None).unwrap();
        view.available(dir.path(), "1.7.0", "notes".into(), true);
        view.finish(Ok(()));
        view.ready = true;
        view.begin(Action::Later, Some("1.7.0")).unwrap();
        view.defer(dir.path()).unwrap();
        view.finish(Ok(()));
        let status = view.payload();
        assert_eq!(status["deferred"], true);
        assert_eq!(status["version"], "1.7.0");
        assert_eq!(status["ready"], true);
        assert_eq!(status["busy"], false);
        let mut restarted = View::default();
        restarted.begin(Action::Background, None).unwrap();
        restarted.available(dir.path(), "1.7.0", "notes".into(), true);
        assert!(restarted.deferred);
        view.begin(Action::Check, None).unwrap();
        view.available(dir.path(), "1.7.0", "notes".into(), true);
        view.finish(Ok(()));
        assert!(!view.deferred && view.ready);
        view.begin(Action::Background, None).unwrap();
        view.available(dir.path(), "1.8.0", "new".into(), true);
        view.finish(Ok(()));
        assert!(!view.ready && !view.deferred);
        assert_eq!(view.payload()["notes"], "new");
    }

    #[test]
    fn missing_stale_and_overlapping_approvals_fail_without_losing_status() {
        let mut view = View::default();
        assert!(view.begin(Action::Install, None).is_err());
        view.version = Some("1.7.0".into());
        for action in [Action::Download, Action::Install, Action::Later] {
            for version in [None, Some(""), Some("1.6.1")] {
                assert!(view.begin(action, version).is_err());
            }
        }
        view.begin(Action::Background, None).unwrap();
        assert!(view.begin(Action::Install, Some("1.7.0")).is_err());
        assert!(view.begin(Action::Check, None).is_err());
        assert_eq!(view.payload()["busy"], true);
        view.finish(Err("offline".into()));
        assert!(view.error && view.message.contains("offline"));
        assert_eq!(view.payload()["busy"], false);
        assert_eq!(view.payload()["version"], "1.7.0");
        view.begin(Action::Install, Some("1.7.0")).unwrap();
        assert!(!view.error);
    }

    #[test]
    fn notification_is_once_per_version_and_profile_and_failed_delivery_can_retry() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let path = marker(a.path(), "1.7.0", "notified");
        assert!(notify_once(&path, || Err("unavailable".into())).is_err());
        let mut sent = 0;
        for path in [
            path.clone(),
            path,
            marker(b.path(), "1.7.0", "notified"),
            marker(a.path(), "1.8.0", "notified"),
        ] {
            notify_once(&path, || {
                sent += 1;
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(sent, 3);
    }

    #[test]
    fn badge_preserves_the_original_and_marks_the_top_right() {
        let icon = Image::new_owned(vec![0; 16 * 16 * 4], 16, 16);
        let marked = badge(&icon);
        assert_eq!(marked.rgba().len(), icon.rgba().len());
        assert!(icon.rgba().iter().all(|&b| b == 0));
        assert!(marked.rgba()[16 * 8 * 4..].iter().all(|&b| b == 0));
        assert_eq!(marked.rgba()[(3 * 16 + 12) * 4 + 3], 255);
    }
}
