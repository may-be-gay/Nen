import { randomBytes, randomInt, createHash } from "node:crypto";
import { mkdir, readdir, readFile, rename, unlink, writeFile } from "node:fs/promises";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const remote = readFileSync(new URL("./remote.html", import.meta.url), "utf8");
const hold = 30 * 86400000;
const expired = (value, at = Date.now()) => value.modified <= at - hold;
const key = () => randomBytes(24).toString("base64url");
const digest = (s) => createHash("sha256").update(s).digest("hex");
const secret = (s) => typeof s === "string" && /^[\w-]{32}$/.test(s);
const cut = (s) => typeof s === "string" && /^[a-f0-9]{64}$/.test(s);
const time = (t) => Number.isFinite(t) && t >= 0 && t <= 86400;
const plain = (s, limit) => typeof s === "string" && s.trim() && s.length <= limit &&
  s.isWellFormed() && !/[\x00-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]/u.test(s);
const validNote = (m) => m && cut(m.cut) && time(m.position) && plain(m.text, 240);
const digits = (n) => String(randomInt(10 ** n)).padStart(n, "0");
const packet = (s, event, data = {}) => {
  if (s.readyState !== 1) return;
  if (s.bufferedAmount > 65536) return s.terminate();
  s.send(JSON.stringify({ type: "companion", data: { event, ...data } }));
};

// Match the original WebSocketServer path check, including proxy query strings.
export const isSession = (url) => url === "/session" || url.startsWith("/session?");

export function allowClient({ req }) {
  const { origin, host } = req.headers;
  if (isSession(req.url) || req.url === "/companion") return !origin;
  if (req.url !== "/phone" || !host) return false;
  return origin === "https://" + host ||
    (/^(localhost|127\.0\.0\.1)(:\d+)?$/.test(host) && origin === "http://" + host);
}

export function serveRemote(req, res) {
  if (req.url !== "/remote" || req.method !== "GET") return false;
  const nonce = key();
  // Some phone browsers require the WebSocket origin to be listed explicitly.
  const host = req.headers.host;
  const ws = /^[a-z0-9.-]+(:\d{1,5})?$/i.test(host || "") ?
    (/^(localhost|127\.0\.0\.1)(:\d+)?$/.test(host) ? " ws://" : " wss://") + host : "";
  res.writeHead(200, {
    "Content-Type": "text/html; charset=utf-8",
    "Content-Security-Policy": "default-src 'none'; style-src 'nonce-" + nonce +
      "'; script-src 'nonce-" + nonce + "'; connect-src 'self'" + ws +
      "; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
    "Cache-Control": "no-store", "Referrer-Policy": "no-referrer",
    "X-Content-Type-Options": "nosniff",
  });
  res.end(remote.replaceAll("%%nonce%%", nonce));
  return true;
}

// The group key stays with its members. The service only persists its digest.
// Group data is independent of the temporary live room and its participants.
function groupStore(dir) {
  const groups = new Map();
  const read = async (id) => {
    const file = join(dir, id + ".json");
    const value = JSON.parse(await readFile(file, "utf8"));
    if (!value || !Number.isSafeInteger(value.modified) || !cut(value.owner) ||
        !Array.isArray(value.notes) || value.notes.length > 100 || !value.notes.every(validNote))
      throw Error();
    if (expired(value)) return unlink(file);
    const mark = value.mark === null ? null : bookmark(value.mark ?? {});
    if (mark === undefined) throw Error();
    groups.set(id, { modified: value.modified, owner: value.owner, mark, notes: value.notes });
  };
  let pending = (async () => {
    if (!dir) return;
    await mkdir(dir, { recursive: true, mode: 0o700 });
    for (const name of await readdir(dir)) {
      if (/^[a-f0-9]{64}\.json$/.test(name)) {
        // Keep an unreadable file for repair. A single damaged record
        // must not block every other group from reconnecting.
        try { await read(name.slice(0, 64)); }
        catch { console.warn("Could not load a saved group."); }
      }
      else if (/^[a-f0-9]{64}\.tmp$/.test(name)) await unlink(join(dir, name));
    }
  })().catch(() => {
    throw Error("Saved groups are unavailable.");
  });
  // Fail closed on a broken disk. Never silently replace an unreadable group.
  pending.catch(() => {});
  const save = async (id, value) => {
    if (dir) {
      const file = join(dir, id);
      if (value) {
        await writeFile(file + ".tmp", JSON.stringify(value), { mode: 0o600 });
        await rename(file + ".tmp", file + ".json");
      } else await unlink(file + ".json");
    }
    if (value) groups.set(id, value);
    else groups.delete(id);
  };
  // Keep mutations in order, including simultaneous notes from different friends.
  const run = (task) => {
    const result = pending.then(async () => {
      try { await task(groups, save); }
      catch { return false; }
      return true;
    });
    pending = result;
    return result;
  };
  return { run, flush: () => pending.catch(() => {}) };
}

function bookmark(m) {
  if (!cut(m.cut) || !time(m.position) || !time(m.duration) || m.duration <= 0 ||
      m.position > m.duration || !Number.isSafeInteger(m.mediaId) || m.mediaId < 1 ||
      m.mediaId > 2147483647 || !Number.isSafeInteger(m.episode) || m.episode < 1 ||
      m.episode > 10000 || !plain(m.title, 200) ||
      (m.edit !== undefined && (!(m.mediaId === 21 || m.mediaId === 269) ||
        typeof m.edit !== "string" || !/^[a-z0-9.-]{1,80}$/.test(m.edit)))) return;
  return { cut: m.cut, mediaId: m.mediaId, episode: m.episode, title: m.title.trim(),
    position: m.position, duration: m.duration, ...(m.edit ? { edit: m.edit } : {}) };
}

export function createCompanion() {
  const store = groupStore(process.env.NEN_GROUP_DIR);
  const invites = new Map(), active = new Set();
  let lastSweep = Date.now();
  const changed = (id, event, data) => {
    for (const peer of active) if (peer.group === id) packet(peer, event, data);
  };
  const endGroup = (id) => {
    for (const peer of active) if (peer.group === id) {
      packet(peer, "removed");
      peer.close();
    }
  };
  const group = async (s, m, groups, save) => {
    // Finish writes accepted before an orderly disconnect.
    if (s.rejected || (!s.group && s.readyState !== 1)) return;
    if (!s.group) {
      if (m.type === "createGroup") {
        if (groups.size >= 500) throw Error();
        const code = key(), owner = key(), id = digest(code);
        await save(id, { modified: Date.now(), owner: digest(owner), notes: [], mark: null });
        s.group = id;
        packet(s, "created", { code, owner });
        return;
      }
      if (m.type !== "joinGroup" || !secret(m.code)) throw Error();
      const id = digest(m.code), value = groups.get(id);
      if (!value || expired(value)) throw Error();
      s.group = id;
      packet(s, "joined", { mark: value.mark });
      return;
    }
    const id = s.group, current = groups.get(id);
    if (!current || expired(current)) throw Error();
    const next = { ...current, modified: Date.now() };
    if (m.type === "deleteGroup" && secret(m.owner) && digest(m.owner) === current.owner) {
      await save(id, null);
      endGroup(id);
    } else if (m.type === "bookmark" || m.type === "clearBookmark") {
      next.mark = m.type === "clearBookmark" ? null : bookmark(m);
      if (next.mark === undefined) throw Error();
      await save(id, next);
      changed(id, "bookmark", { mark: next.mark });
    } else if (m.type === "note" && validNote(m)) {
      const note = { cut: m.cut, position: m.position, text: m.text.trim() };
      next.notes = [...current.notes, note].slice(-100);
      await save(id, next);
      packet(s, "saved", { cut: m.cut });
    } else if (m.type === "readNotes" && cut(m.cut) && time(m.position)) {
      const notes = current.notes.filter((n) => n.cut === m.cut && n.position <= m.position)
        .sort((a, b) => a.position - b.position).slice(-40)
        .map(({ position, text }) => ({ position, text }));
      packet(s, "notes", { cut: m.cut, notes });
    } else throw Error();
  };

  const pair = (s, m) => {
    if (s.phone) {
      if (m.type !== "pair" || typeof m.code !== "string" || !/^\d{8}$/.test(m.code)) throw Error();
      const desktop = invites.get(m.code);
      if (!desktop || desktop.expires <= Date.now() || desktop.peer || desktop.readyState !== 1) throw Error();
      invites.delete(m.code);
      s.peer = desktop;
      desktop.peer = s;
      const check = digits(4);
      s.expires = desktop.expires = Date.now() + 60000;
      packet(desktop, "request", { check });
      packet(s, "request", { check });
    } else {
      if (m.type !== "remote" || invites.size >= 500) throw Error();
      let code;
      do { code = digits(8); } while (invites.has(code));
      s.code = code;
      s.expires = Date.now() + 120000;
      invites.set(code, s);
      packet(s, "code", { code });
    }
  };
  const control = (s, m) => {
    const peer = s.peer;
    if (!peer || peer.readyState !== 1 || s.expires <= Date.now()) throw Error();
    if (!s.paired) {
      if (s.phone || m.type !== "approve") throw Error();
      s.paired = peer.paired = true;
      s.expires = peer.expires = Date.now() + 4 * 3600000;
      packet(s, "paired");
      packet(peer, "paired");
    } else if (s.phone && m.type === "command") {
      if (["play", "pause", "next", "backward", "forward"].includes(m.action)) {
        packet(peer, "command", { action: m.action });
      } else if (m.action === "skip") {
        // Only relay an active desktop offer. Ignore late or repeated taps.
        if (peer.offer && peer.offer === m.offer) {
          peer.offer = 0;
          packet(peer, "command", { action: "skip", offer: m.offer });
        }
      } else if (m.action === "search" && plain(m.text, 120)) {
        packet(peer, "command", { action: "search", text: m.text.trim() });
      } else throw Error();
    } else if (!s.phone && m.type === "remoteState" &&
        ["idle", "busy", "paused", "playing"].includes(m.state)) {
      const state = { state: m.state, next: m.next === true, seek: m.seek === true };
      s.offer = 0;
      if (state.seek && (state.state === "playing" || state.state === "paused") &&
          ["intro", "outro", "recap"].includes(m.skip) &&
          Number.isSafeInteger(m.offer) && m.offer > 0 && m.offer <= 0xffffffff) {
        state.skip = m.skip;
        state.offer = s.offer = m.offer;
      }
      packet(peer, "state", state);
    } else throw Error();
  };

  const connect = (s, phone) => {
    active.add(s);
    s.phone = phone;
    s.expires = Date.now() + (phone ? 120000 : 10000);
    let credits = 12, last = Date.now(), writes = 0;
    const reject = () => {
      s.rejected = true;
      packet(s, "failed");
      s.close(1008);
    };
    s.on("message", (raw, binary) => {
      if (s.readyState !== 1 || s.rejected) return;
      try {
        credits = Math.min(12, credits + (Date.now() - last) / 250);
        last = Date.now();
        if (binary || --credits < 0 || s.expires <= last) throw Error();
        const m = JSON.parse(raw.toString());
        if (!s.role) {
          if (phone || m.type === "remote") {
            s.role = "remote";
            pair(s, m);
            return;
          }
          if (m.type !== "createGroup" && m.type !== "joinGroup") throw Error();
          s.role = "group";
          s.expires = last + 12 * 3600000;
        } else if (!phone && m.type === "ping" && Number.isSafeInteger(m.sent)) {
          s.send(JSON.stringify({ type: "pong", sent: m.sent, now: last }));
          return;
        }
        if (s.role === "remote") return control(s, m);
        if (m.type !== "readNotes" && ++writes > 300) throw Error();
        store.run((groups, save) => group(s, m, groups, save)).then((ok) => {
          if (!ok) reject();
        }, reject);
      } catch { reject(); }
    });
    s.on("error", () => s.terminate());
    s.on("close", () => {
      active.delete(s);
      if (s.code && invites.get(s.code) === s) invites.delete(s.code);
      if (s.peer?.readyState === 1) s.peer.close();
    });
  };

  return {
    connect, flush: store.flush,
    tick() {
      const now = Date.now();
      for (const s of active) if (s.expires <= now) s.close();
      if (now - lastSweep < 600000) return;
      lastSweep = now;
      store.run(async (groups, save) => {
        for (const [id, value] of groups) if (expired(value, now)) {
          await save(id, null);
          endGroup(id);
        }
      }).catch(() => {});
    },
  };
}
