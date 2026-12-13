"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);

const folderInput = $("folder");
const portInput = $("port");
const pinEnabled = $("pin-enabled");
const pinInput = $("pin");
const browseBtn = $("browse");
const actionBtn = $("action");
const progress = $("progress");
const dot = $("dot");
const statusTitle = $("status-title");
const statusDetail = $("status-detail");
const localLabel = $("local-url");
const publicLink = $("public-url");
const copyBtn = $("copy");
const openBtn = $("open");
const clearLogBtn = $("clear-log");
const logBox = $("log");
const banner = $("banner");
const toastBox = $("toast");

let state = "stopped";
let publicUrl = "";
let localUrl = "";

const STATUS_TITLES = {
  stopped: "Stopped",
  starting: "Starting...",
  online: "Online",
  stopping: "Stopping...",
  error: "Error",
};

const STATUS_COLORS = {
  stopped: "#94a3b8",
  starting: "#d97706",
  online: "#16a34a",
  stopping: "#d97706",
  error: "#dc2626",
};

function setState(next, detail) {
  state = next;
  dot.style.background = STATUS_COLORS[next] || STATUS_COLORS.stopped;
  dot.style.boxShadow = `0 0 0 3px ${STATUS_COLORS[next] || STATUS_COLORS.stopped}30`;
  statusTitle.textContent = STATUS_TITLES[next] || next;
  statusTitle.style.color = next === "error" ? "#b91c1c" : "";
  if (detail !== undefined) statusDetail.textContent = detail;

  const locked = next === "starting" || next === "online" || next === "stopping";
  folderInput.disabled = locked;
  browseBtn.disabled = locked;
  portInput.disabled = locked;
  pinEnabled.disabled = locked;
  pinInput.disabled = locked || !pinEnabled.checked;

  if (next === "starting" || next === "online") {
    actionBtn.textContent = "Stop Hosting";
    actionBtn.className = "action stop";
    actionBtn.disabled = false;
  } else if (next === "stopping") {
    actionBtn.textContent = "Stopping...";
    actionBtn.className = "action";
    actionBtn.disabled = true;
  } else {
    actionBtn.textContent = "Start Hosting";
    actionBtn.className = "action primary";
    actionBtn.disabled = false;
  }

  progress.classList.toggle("hidden", next !== "starting" && next !== "stopping");
}

function setLink(url) {
  publicUrl = url || "";
  if (publicUrl) {
    publicLink.textContent = publicUrl;
    publicLink.classList.remove("disabled");
    publicLink.title = "Click to open";
    copyBtn.disabled = false;
    openBtn.disabled = false;
  } else {
    publicLink.textContent = "Not hosting yet";
    publicLink.classList.add("disabled");
    publicLink.title = "";
    copyBtn.disabled = true;
    openBtn.disabled = true;
  }
}

function addLog(line) {
  if (!line) return;
  const existing = logBox.textContent ? `${logBox.textContent}\n` : "";
  const lines = `${existing}${line}`.split("\n").slice(-400);
  logBox.textContent = lines.join("\n");
  logBox.scrollTop = logBox.scrollHeight;
}

let toastTimer = null;
function toast(message, isError = false) {
  toastBox.textContent = message;
  toastBox.classList.toggle("error", isError);
  toastBox.classList.remove("hidden");
  requestAnimationFrame(() => toastBox.classList.add("show"));
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    toastBox.classList.remove("show");
    setTimeout(() => toastBox.classList.add("hidden"), 200);
  }, isError ? 6000 : 3000);
}

async function refreshCloudflared(silent) {
  let found = null;
  try {
    found = await invoke("check_cloudflared");
  } catch (err) {
    addLog(`Could not check for cloudflared: ${err}`);
  }
  banner.classList.toggle("hidden", Boolean(found));
  if (!silent) {
    addLog(
      found
        ? `cloudflared found: ${found}`
        : "cloudflared.exe was not found in bin/ or PATH."
    );
  }
  return found;
}

async function startHosting() {
  const folder = folderInput.value.trim();
  if (!folder) {
    toast("Choose a folder to share first");
    folderInput.focus();
    return;
  }

  const port = Number(portInput.value);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    toast("Enter a port between 1 and 65535");
    portInput.focus();
    return;
  }

  const usePin = pinEnabled.checked;
  const pin = usePin ? pinInput.value.trim() : null;
  if (usePin && pin.length < 4) {
    toast("The PIN must be at least 4 characters long");
    pinInput.focus();
    return;
  }

  const found = await refreshCloudflared(true);
  if (!found) {
    toast("cloudflared.exe is missing. See the banner above for instructions.", true);
    return;
  }

  setLink("");
  localLabel.textContent = "";
  setState("starting", "Starting the local server and Cloudflare tunnel...");
  addLog(`Starting hosting for ${folder} on port ${port}...`);

  try {
    localStorage.setItem("qhs.folder", folder);
    localStorage.setItem("qhs.port", String(port));
  } catch (_) {}

  try {
    const info = await invoke("start_hosting", {
      folder,
      port,
      pin,
    });
    localUrl = info.localUrl || `http://127.0.0.1:${info.port}`;
    localLabel.textContent = `Local: ${localUrl}`;
    if (state === "starting" && !publicUrl) {
      statusDetail.textContent = usePin
        ? "PIN protection is on. Waiting for the public link..."
        : "Read-only server running. Waiting for the public link...";
    }
  } catch (err) {
    const message = String(err);
    addLog(`Error: ${message}`);
    setState("error", "Could not start hosting.");
    toast(message, true);
  }
}

async function stopHosting() {
  setState("stopping", "Closing the tunnel and stopping the local server...");
  try {
    await invoke("stop_hosting");
    addLog("Hosting stopped.");
  } catch (err) {
    addLog(`Stop error: ${err}`);
  }
  localLabel.textContent = "";
  localUrl = "";
  setLink("");
  setState("stopped", "Pick a folder and press Start Hosting.");
}

async function copyLink() {
  if (!publicUrl) return;
  try {
    await navigator.clipboard.writeText(publicUrl);
  } catch (_) {
    const area = document.createElement("textarea");
    area.value = publicUrl;
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    document.execCommand("copy");
    area.remove();
  }
  const original = copyBtn.textContent;
  copyBtn.textContent = "Copied!";
  setTimeout(() => (copyBtn.textContent = original), 1200);
  toast("Link copied to clipboard");
}

async function openPublic() {
  if (!publicUrl) return;
  try {
    await invoke("open_url", { url: publicUrl });
  } catch (err) {
    toast(String(err), true);
  }
}

/* ---------------------------------------------------------------- events */

actionBtn.addEventListener("click", () => {
  if (state === "starting" || state === "online") {
    stopHosting();
  } else if (state === "stopped" || state === "error") {
    startHosting();
  }
});

browseBtn.addEventListener("click", async () => {
  try {
    const selected = await invoke("pick_folder");
    if (selected) {
      folderInput.value = selected;
      addLog(`Selected folder: ${selected}`);
    }
  } catch (err) {
    toast(`Could not open the folder picker: ${err}`, true);
  }
});

pinEnabled.addEventListener("change", () => {
  const locked = state === "starting" || state === "online" || state === "stopping";
  pinInput.disabled = locked || !pinEnabled.checked;
  if (!pinInput.disabled) pinInput.focus();
});

copyBtn.addEventListener("click", copyLink);
openBtn.addEventListener("click", openPublic);
publicLink.addEventListener("click", openPublic);
publicLink.addEventListener("keydown", (event) => {
  if (event.key === "Enter" || event.key === " ") {
    event.preventDefault();
    openPublic();
  }
});

clearLogBtn.addEventListener("click", () => {
  logBox.textContent = "";
});

$("open-bin").addEventListener("click", async () => {
  try {
    const dir = await invoke("open_bin_folder");
    addLog(`bin folder: ${dir}`);
  } catch (err) {
    toast(String(err), true);
  }
});

$("recheck").addEventListener("click", async () => {
  const found = await refreshCloudflared(false);
  toast(found ? "cloudflared is ready" : "cloudflared.exe still not found", !found);
});

/* -------------------------------------------------------------- lifecycle */

async function init() {
  try {
    const savedFolder = localStorage.getItem("qhs.folder");
    if (savedFolder) folderInput.value = savedFolder;
    const savedPort = localStorage.getItem("qhs.port");
    if (savedPort) portInput.value = savedPort;
  } catch (_) {}

  setState("stopped");
  setLink("");

  await listen("qhs:log", (event) => addLog(event.payload));
  await listen("qhs:url", (event) => {
    const url = String(event.payload || "");
    if (!url) return;
    setLink(url);
    setState(
      "online",
      pinEnabled.checked
        ? "PIN protection is on. Share the link with people you trust."
        : "Anyone with the link can browse the shared folder."
    );
    addLog(`Public link: ${url}`);
    toast("Public link is live");
  });
  await listen("qhs:tunnel-exit", async (event) => {
    const code = event.payload;
    if (state === "stopping" || state === "stopped") return;
    setLink("");
    setState("error", `cloudflared stopped unexpectedly (exit code ${code}).`);
    addLog(`cloudflared exited with code ${code}.`);
    toast("cloudflared stopped unexpectedly. See Activity for details.", true);
    try {
      await invoke("stop_hosting");
    } catch (_) {}
  });
  await listen("qhs:host-error", async (event) => {
    const message = String(event.payload || "Hosting failed.");
    setState("error", message);
    addLog(`Error: ${message}`);
    toast(message, true);
    try {
      await invoke("stop_hosting");
    } catch (_) {}
  });
  await listen("qhs:stopped", () => {
    localLabel.textContent = "";
    localUrl = "";
    setLink("");
    if (state !== "error") {
      setState("stopped", "Pick a folder and press Start Hosting.");
    }
  });

  await refreshCloudflared(false);
  addLog("QHS ready.");
}

init().catch((err) => {
  addLog(`Startup error: ${err}`);
  toast(`Startup error: ${err}`, true);
});
