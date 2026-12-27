"use strict";

// Installer only. Use Nen's own safeStorage API under the original Windows user.
const { app, safeStorage } = require("electron");
const { spawnSync } = require("node:child_process");
const { createHash } = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

const root = path.join(app.getPath("appData"), "Nen");
const local = path.join(process.env.LOCALAPPDATA, "Nen");
const destination = path.join(local, "pending-signins.bin");
app.disableHardwareAcceleration();

function read(file, limit) {
  const info = fs.lstatSync(file);
  if (!info.isFile() || info.size < 1 || info.size > limit) throw Error("Invalid Nen file");
  return fs.readFileSync(file);
}
function document(file) {
  const data = JSON.parse(read(file, 64 * 1024 * 1024));
  if ((data.schemaVersion ?? 1) !== 1) throw Error("Unsupported profile");
  return data;
}

// Only the protected result crosses back from Windows. Input uses a private pipe,
// never a command argument, a log, an environment variable or a plaintext file.
function protect(records) {
  const input = Buffer.from(JSON.stringify(records));
  try {
    if (input.length > 4 * 1024 * 1024) return;
    const powershell = path.join(process.env.SystemRoot, "System32/WindowsPowerShell/v1.0/powershell.exe");
    const script = [
      "$ErrorActionPreference='Stop'",
      "Add-Type -AssemblyName System.Security",
      "$stream = [IO.MemoryStream]::new()",
      "[Console]::OpenStandardInput().CopyTo($stream)",
      "$sealed = [Security.Cryptography.ProtectedData]::Protect($stream.ToArray(), $null, 'CurrentUser')",
      "[Console]::OpenStandardOutput().Write($sealed, 0, $sealed.Length)"
    ].join("\n");
    const { status, stdout } = spawnSync(powershell, [
      "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script
    ], {
      input, windowsHide: true, timeout: 8000, maxBuffer: 5 * 1024 * 1024,
      env: { ...process.env, PSModulePath: path.join(path.dirname(powershell), "Modules") }
    });
    if (status === 0 && stdout?.length) return stdout;
  } finally {
    input.fill(0);
  }
}

async function migrate() {
  if (path.relative(root, app.getPath("userData")) || fs.existsSync(path.join(local, "Desktop"))) return;
  if (!fs.lstatSync(root).isDirectory() || !await safeStorage.isAsyncEncryptionAvailable()) return;
  const state = document(path.join(root, "state.json"));
  const profiles = state.profiles ? state.profiles.list : [{ id: "" }];
  const records = [];
  for (const profile of profiles) {
    const id = profile.id;
    if (state.profiles && (typeof id !== "string" || !/^[a-f0-9]{16}$/i.test(id))) continue;
    const dir = id ? path.join(root, "profiles", id) : root;
    let data;
    try {
      if (id && (!fs.lstatSync(path.dirname(dir)).isDirectory() || !fs.lstatSync(dir).isDirectory())) continue;
      data = id ? document(path.join(dir, "profile.json")) : state;
    } catch {
      continue;
    }
    for (const key of ["anilist", "mal"]) {
      const account = data[key];
      if (account?.connected === false) continue;
      const user = (account?.connected === true && account.user) || profile[key + "User"];
      if (typeof user !== "string" || !user.trim() || user.length > 100 || /[\x00-\x1f\x7f]/.test(user)) continue;
      try {
        const bytes = read(path.join(dir, key + "-token.bin"), 32768);
        const { result } = await safeStorage.decryptStringAsync(bytes);
        if (typeof result !== "string" || !result) continue;
        records.push({ id, key, user: user.trim(), hash: createHash("sha256").update(bytes).digest("hex"), session: result });
      } catch {
        // One unavailable sign-in must not block any other provider or profile.
      }
    }
  }
  if (!records.length) return;
  const sealed = protect(records);
  if (!sealed) return;
  fs.mkdirSync(local, { recursive: true });
  if (!fs.lstatSync(local).isDirectory()) return;
  const tmp = destination + "." + process.pid;
  fs.writeFileSync(tmp, sealed, { flag: "wx" });
  try {
    fs.renameSync(tmp, destination);
  } finally {
    fs.rmSync(tmp, { force: true });
  }
}

app.whenReady().then(migrate).then(() => app.exit(0), () => app.exit(1));
