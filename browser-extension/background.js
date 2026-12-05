const api = globalThis.browser ?? chrome;
const HOST = "dev.filemanager.files";
const pending = new Map();
let prompts = Promise.resolve();
const marker = (id) => "capture-pending-" + id;

function native(message) {
  return api.runtime.sendNativeMessage(HOST, message).then((response) => {
    if (!response?.ok) throw new Error(response?.error ?? "Files did not reply.");
    return response.data;
  });
}

api.runtime.onInstalled.addListener(() => {
  api.contextMenus.create({
    id: "send-link",
    title: "Download with Omarchy Files",
    contexts: ["link", "image", "audio", "video"],
    targetUrlPatterns: ["http://*/*", "https://*/*"],
  });
});

api.contextMenus.onClicked.addListener((event) => {
  if (event.menuItemId !== "send-link") return;
  const url = event.linkUrl || event.srcUrl;
  if (!url) return;
  void native({action: "enqueue", url}).then(() => setBadge("+"), (error) => {
    void api.storage.local.set({lastError: error.message});
    setBadge("!");
  });
});

function setBadge(text) {
  void api.action.setBadgeText({text});
}

api.runtime.onMessage.addListener((message, sender, respond) => {
  if (sender.id !== api.runtime.id || sender.url !== api.runtime.getURL("popup.html")) return false;
  if (!["snapshot", "enqueue", "control", "openDownloads"].includes(message?.action)) return false;
  if (message.action === "enqueue" && message.expected_bytes != null) return false;
  native(message).then(
    (data) => respond({ok: true, data}),
    (error) => respond({ok: false, error: error.message}),
  );
  return true;
});

function directTransfer(item) {
  if (item.incognito || item.byExtensionId || item.paused || item.state !== "in_progress"
      || item.danger !== "safe" || !Number.isSafeInteger(item.totalBytes) || item.totalBytes <= 0) return null;
  for (const source of [item.finalUrl, item.url]) {
    if (!source) continue;
    try {
      const url = new URL(source);
      if (["http:", "https:"].includes(url.protocol) && !url.search && !url.username && !url.password) {
        return url.href;
      }
    } catch {
      // A direct original link may still be usable after a signed redirect.
    }
  }
  return null;
}

function askFiles(message, signal) {
  if (signal.aborted) return Promise.resolve(null);
  // The port keeps the service worker alive while Files waits for the user.
  return new Promise((resolve, reject) => {
    const port = api.runtime.connectNative(HOST);
    const close = () => {
      signal.removeEventListener("abort", abort);
      port.disconnect();
    };
    const abort = () => {
      close();
      resolve(null);
    };
    signal.addEventListener("abort", abort, {once: true});
    port.onMessage.addListener((response) => {
      close();
      if (response?.ok) resolve(response.data);
      else reject(new Error(response?.error ?? "Files did not reply."));
    });
    port.onDisconnect.addListener(() => {
      signal.removeEventListener("abort", abort);
      reject(new Error(api.runtime.lastError?.message ?? "Files closed the download connection."));
    });
    try {
      port.postMessage(message);
    } catch (error) {
      close();
      reject(error);
    }
  });
}

function isCancelled(item) {
  return item?.state === "interrupted" && item.error === "USER_CANCELED";
}

async function findDownload(id) {
  const [item] = await api.downloads.search({id});
  return item;
}

async function enabled() {
  return (await api.storage.local.get("capture")).capture !== false;
}

async function capture(item) {
  if (!directTransfer(item) || pending.has(item.id) || pending.size >= 3) return;
  const stop = new AbortController();
  pending.set(item.id, stop);
  const key = marker(item.id);
  let marked = false;
  let cancelRequested = false;
  let job;
  try {
    await recovered;
    if (stop.signal.aborted || !await enabled()) return;
    const current = await findDownload(item.id);
    const url = current && directTransfer(current);
    if (!url) return;
    await api.storage.local.set({[key]: {}});
    marked = true;
    await api.downloads.pause(item.id);
    const name = current.filename?.split(/[/\\]/).pop() || undefined;
    const details = {url, name, expected_bytes: current.totalBytes};
    const prompt = prompts.then(async () => {
      if (stop.signal.aborted) return null;
      const waiting = await findDownload(item.id);
      if (waiting?.state !== "in_progress" || !waiting.paused) return null;
      return askFiles({action: "promptCapture", ...details}, stop.signal);
    });
    prompts = prompt.catch(() => {});
    const destination = await prompt;
    if (!destination || stop.signal.aborted || !await enabled()) return;
    job = (await native({action: "stageCapture", url, destination, expected_bytes: current.totalBytes})).id;
    const waiting = await findDownload(item.id);
    if (waiting?.state !== "in_progress" || !waiting.paused || stop.signal.aborted) return;
    await api.storage.local.set({[key]: {job}});
    cancelRequested = true;
    await api.downloads.cancel(item.id);
  } catch {
    if (!stop.signal.aborted && marked && !cancelRequested) {
      void api.storage.local.set({lastError: "Files could not take over the download. It will continue in the browser."});
    }
  } finally {
    try {
      if (marked) await settleCapture(item.id, job, cancelRequested);
    } catch {
      setBadge("!");
    } finally {
      pending.delete(item.id);
    }
  }
}

async function settleCapture(id, job, cancelRequested) {
  const item = await findDownload(id);
  if (job && cancelRequested && isCancelled(item)) {
    await native({action: "acceptCapture", id: job});
    setBadge("+");
  } else {
    // Resume independently of Hydra cleanup so a worker failure cannot strand the browser.
    if (item?.state === "in_progress" && item.paused) await api.downloads.resume(id);
    if (job) await native({action: "rejectCapture", id: job}).catch(() => {});
  }
  await api.storage.local.remove(marker(id));
}

api.storage.onChanged.addListener((changes, area) => {
  if (area === "local" && changes.capture?.newValue === false) {
    for (const stop of pending.values()) stop.abort();
  }
});

api.downloads.onCreated.addListener((item) => { void capture(item); });
api.downloads.onChanged.addListener((change) => {
  if (!change.totalBytes?.current && !change.filename?.current && !change.danger?.current) return;
  void findDownload(change.id).then((item) => {
    if (item) return capture(item);
  }).catch(() => {});
});

async function recoverCaptures() {
  const saved = await api.storage.local.get(null);
  for (const [key, value] of Object.entries(saved)) {
    if (!key.startsWith("capture-pending-")) continue;
    const id = Number(key.slice("capture-pending-".length));
    if (!Number.isSafeInteger(id)) continue;
    await settleCapture(id, value.job, Boolean(value.job)).catch(() => {});
  }
}

const recovered = recoverCaptures().catch(() => {});
