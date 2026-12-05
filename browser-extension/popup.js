const api = globalThis.browser ?? chrome;
const url = document.querySelector("#url");
const capture = document.querySelector("#capture");
const queue = document.querySelector("#queue");
const notice = document.querySelector("#notice");
let refreshing = false;
let fingerprint = "";

async function request(message) {
  const response = await api.runtime.sendMessage(message);
  if (!response?.ok) throw new Error(response?.error ?? "Files did not reply.");
  return response.data;
}

function say(text, good = false) {
  notice.textContent = text || "";
  notice.hidden = !text;
  notice.classList.toggle("good", good);
}

function formatSize(bytes) {
  if (bytes < 1024) return bytes + " B";
  const order = Math.min(4, Math.floor(Math.log(bytes) / Math.log(1024)));
  return (bytes / 1024 ** order).toFixed(1) + " " + ["B", "KiB", "MiB", "GiB", "TiB"][order];
}

function applyTheme(theme) {
  if (!theme) return;
  for (const name of ["surface", "rail", "ink", "muted", "line", "accent", "selected", "hover", "error"]) {
    if (/^#[0-9a-f]{6}$/i.test(theme[name])) document.documentElement.style.setProperty("--" + name, theme[name]);
  }
  document.documentElement.style.colorScheme = theme.dark ? "dark" : "light";
}

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
}

function render(jobs) {
  const signature = JSON.stringify(jobs);
  if (fingerprint === signature) return;
  fingerprint = signature;
  const focused = document.activeElement?.dataset.jobAction;
  queue.replaceChildren();
  if (!jobs.length) {
    queue.append(el("li", "empty", "No downloads in Files."));
    return;
  }
  const statuses = {Unpublished: "Ready to save", Resolving: "Connecting"};
  for (const job of jobs) {
    const row = el("li");
    const info = el("div", "info");
    const detail = [statuses[job.status] || job.status, formatSize(job.done)];
    if (job.speed > 0) detail.push(formatSize(job.speed) + "/s");
    info.append(el("strong", "name", job.name), el("div", "detail", detail.join(" · ")));
    if (job.issue) info.append(el("div", "detail", job.issue));
    if (job.total > 0) {
      const bar = el("div", "bar");
      const fill = el("span");
      fill.style.width = Math.max(0, Math.min(100, 100 * job.done / job.total)) + "%";
      bar.append(fill);
      info.append(bar);
    }
    row.append(info);
    const command = {
      Queued: "Pause", Resolving: "Pause", Downloading: "Pause",
      Paused: "Resume", Failed: "Retry",
    }[job.status];
    if (command) {
      const button = el("button", "", command);
      button.dataset.jobAction = job.id + command;
      button.onclick = async () => {
        button.disabled = true;
        try {
          await request({action: "control", id: job.id, command});
          await refresh();
        } catch (error) {
          say(error.message);
        } finally {
          button.disabled = false;
        }
      };
      row.append(button);
    }
    queue.append(row);
  }
  if (focused) [...queue.querySelectorAll("button")].find((button) => button.dataset.jobAction === focused)?.focus();
}

async function refresh() {
  if (refreshing) return;
  refreshing = true;
  try {
    const data = await request({action: "snapshot"});
    applyTheme(data.theme);
    render(data.jobs);
    if (data.queueError) say(data.queueError);
    else if (notice.dataset.offline) say("");
    delete notice.dataset.offline;
  } catch {
    say("Connect the Files browser host to use the download queue.");
    notice.dataset.offline = "yes";
  } finally {
    refreshing = false;
  }
}

document.querySelector("#add").onsubmit = async (event) => {
  event.preventDefault();
  const button = event.submitter;
  button.disabled = true;
  try {
    await request({action: "enqueue", url: url.value.trim()});
    url.value = "";
    say("Added to the Files queue.", true);
    await refresh();
  } catch (error) {
    say(error.message);
  } finally {
    button.disabled = false;
  }
};

document.querySelector("#use-tab").onclick = async () => {
  const [tab] = await api.tabs.query({active: true, currentWindow: true});
  if (tab?.url && /^https?:\/\//.test(tab.url)) {
    url.value = tab.url;
    url.focus();
  } else {
    say("The current tab has no web link.");
  }
};
document.querySelector("#open").onclick = () => request({action: "openDownloads"}).catch((error) => say(error.message));
capture.onchange = async () => {
  const enabled = capture.checked;
  try {
    await api.storage.local.set({capture: enabled});
  } catch {
    capture.checked = !enabled;
    say("Could not save your capture setting.");
  }
};
void api.storage.local.get(["capture", "lastError"]).then((settings) => {
  capture.checked = settings.capture !== false;
  if (settings.lastError) {
    say(settings.lastError);
    void api.storage.local.remove("lastError");
  }
});
void api.action.setBadgeText({text: ""});
void refresh();
setInterval(refresh, 1700);
