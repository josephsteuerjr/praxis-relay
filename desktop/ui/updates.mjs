// The native controller owns timers, deferrals and the verified download.
// A tray action may race an outstanding IPC reply, so render only the latest revision.
const $ = id => document.getElementById(id);
let starting = false;

export async function readAutostart(action = "status") {
  if (starting) return;
  starting = true;
  const toggle = $("autostart"), repair = $("repair-autostart"), retry = $("retry-autostart");
  const status = $("autostart-status");
  toggle.disabled = repair.disabled = retry.disabled = true;
  try {
    const result = await window.__TAURI__.core.invoke("relay_autostart", { action });
    toggle.checked = result.enabled;
    toggle.disabled = !result.supported || result.misplaced;
    repair.hidden = !result.supported || !result.misplaced;
    $("autostart-banner").hidden = repair.hidden;
    status.textContent = result.message;
    status.classList.remove("update-error");
    retry.hidden = true;
  } catch (error) {
    if (action === "enable" || action === "disable") toggle.checked = action === "disable";
    status.textContent = String(error);
    status.classList.add("update-error");
    repair.hidden = true;
    retry.hidden = false;
  } finally {
    starting = repair.disabled = retry.disabled = false;
  }
}

export function bindUpdates({ beforeInstall, toast }) {
  const dialog = $("update-dialog");
  let current = {}, pending = "", failure = "";
  const invoke = (action, version = null) =>
    window.__TAURI__.core.invoke("relay_update", { action, version });

  function render() {
    const { version, portable, ready, deferred, notes } = current;
    const busy = !!current.busy || !!pending;
    const message = failure || current.message || "Стабильные выпуски на GitHub. Установка только вручную.";
    for (const id of ["update-status", "release-status", "update-progress"]) {
      $(id).textContent = message;
      $(id).classList.toggle("update-error", !!failure || !!current.error);
    }
    $("update-banner").hidden = !version || deferred;
    $("update-title").textContent = version ? (ready
      ? `Praxis Relay ${version} готов к установке`
      : `Доступен Praxis Relay ${version}`) : "";
    $("update-progress").hidden = !busy && !failure && !current.error;
    $("banner-action").textContent = ready ? (portable ? "Обновить…" : "Открыть пакет…") : "Скачать";
    $("banner-action").disabled = busy;
    $("check-update").disabled = $("open-update-data").disabled = busy;
    $("view-update").hidden = !version;
    $("view-update").textContent = `Обновить до ${version}…`;

    $("release-title").textContent = version ? `Praxis Relay ${version}` : "Обновление реле";
    $("release-changes").hidden = !version;
    $("release-notes").textContent = notes || "Для этого выпуска нет описания изменений.";
    $("release-effect").hidden = !version || pending === "install";
    $("release-effect").textContent = portable
      ? "Реле дождётся завершения запросов и перезапустится. Входы и настройки сохранятся."
      : "Откроется установочный пакет. Закрой реле и заверши установку в системе.";
    $("close-update").disabled = pending === "install";
    $("check-again").hidden = !!version;
    $("check-again").disabled = busy;
    $("download-update").hidden = !version || ready;
    $("install-update").hidden = !version;
    $("download-update").disabled = $("install-update").disabled = busy;
    $("install-update").textContent = portable
      ? (ready ? "Обновить и перезапустить" : "Скачать и перезапустить")
      : (ready ? "Открыть пакет" : "Скачать и открыть пакет");
    for (const button of document.querySelectorAll("[data-update-later]")) {
      button.hidden = !version || deferred;
      button.disabled = busy;
    }
  }

  function receive(next) {
    if (next.revision < current.revision) return;
    // Never switch an open confirmation to a different target under the pointer.
    if (dialog.open && current.version && next.version && current.version !== next.version) {
      dialog.close();
      toast("Доступна другая версия. Проверь изменения перед установкой.");
    }
    current = next;
    failure = "";
    render();
  }
  async function status() {
    try {
      receive(await invoke("status"));
    } catch (error) {
      failure = `Не удалось получить состояние обновления. ${error}`;
      render();
    }
  }
  function details() {
    render();
    $("toast").hidden = true;
    if (!dialog.open) dialog.showModal();
    $("release-changes").scrollTop = 0;
    $("release-body").scrollTop = 0;
  }
  async function act(action) {
    if (pending || current.busy) return;
    const version = action === "check" ? null : current.version;
    if (action !== "check" && !version) return;
    pending = action;
    failure = "";
    render();
    try {
      if (action === "install") {
        await beforeInstall();
        if (starting) throw new Error("Дождись завершения настройки автозапуска.");
        if (version !== current.version) throw new Error("Проверь новую версию ещё раз.");
      }
      const result = await invoke(action, version);
      receive(result);
      if (action === "later" && result.deferred && !result.error) {
        dialog.close();
        toast("Эта версия останется в настройках → Данные");
      }
    } catch (error) {
      failure = error instanceof Error ? error.message : String(error);
    } finally {
      pending = "";
      render();
      if (dialog.open && (failure || current.error)) $("release-status").scrollIntoView({ block: "nearest" });
    }
  }

  $("autostart").onchange = e => readAutostart(e.target.checked ? "enable" : "disable");
  $("repair-autostart").onclick = () => readAutostart("repair");
  $("retry-autostart").onclick = () => readAutostart();
  $("check-update").onclick = $("check-again").onclick = () => act("check");
  $("banner-action").onclick = () => current.ready ? details() : act("download");
  $("download-update").onclick = () => act("download");
  $("install-update").onclick = () => act("install");
  $("close-update").onclick = () => dialog.close();
  dialog.oncancel = event => { if (pending === "install") event.preventDefault(); };
  for (const button of document.querySelectorAll("[data-update-details]")) button.onclick = details;
  for (const button of document.querySelectorAll("[data-update-later]")) button.onclick = () => act("later");

  return {
    async start() {
      void readAutostart();
      const events = window.__TAURI__.event;
      try {
        await events?.listen("update-state", ({ payload }) => receive(payload));
        await events?.listen("update-details", () => { details(); void status(); });
      } catch (error) {
        toast(`Не удалось подключить события обновлений. ${error}`);
      }
      await status();
    },
  };
}
