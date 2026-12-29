import { allowClient, createCompanion, isSession, serveRemote } from "./companion.mjs";
import { createServer } from "node:http";
import { randomBytes, randomUUID } from "node:crypto";
import { pathToFileURL } from "node:url";
import { WebSocketServer, WebSocket } from "ws";

const roomLimit = 20;
const checkEpisode = (m) => {
  if (
    !Number.isSafeInteger(m.mediaId) ||
    m.mediaId < 1 ||
    m.mediaId > 2147483647 ||
    !Number.isSafeInteger(m.episode) ||
    m.episode < 1 ||
    m.episode > 10000
  )
    throw Error("Invalid episode.");
};
const sameEpisode = (a, b) =>
  !!a && a.mediaId === b.mediaId && a.episode === b.episode && (a.edit || "") === (b.edit || "");
const displayTitle = (m) => {
  if (m.title === undefined) return `Anime #${m.mediaId}`;
  if (
    typeof m.title !== "string" ||
    !m.title.trim() ||
    m.title.length > 200 ||
    !m.title.isWellFormed() ||
    /[\x00-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]/u.test(m.title)
  )
    throw Error("Invalid title.");
  return m.title.trim();
};
const sortQueue = (r) =>
  r.queue.sort((a, b) =>
    (r.plus ? Number(b.approved) - Number(a.approved) : 0) ||
    (r.manualOrder && a.approved ? 0 : b.votes.length - a.votes.length) ||
    a.order - b.order);

// One hundred long messages can exceed the desktop's 100,000-byte frame
// limit. Keep the newest complete messages, including non-ASCII text.
function historyForJoin(messages) {
  let start = messages.length;
  let bytes = Buffer.byteLength('{"type":"history","messages":[]}');
  while (start > 0) {
    bytes += Buffer.byteLength(JSON.stringify(messages[start - 1])) + 1;
    if (bytes > 100000) break;
    start--;
  }
  return messages.slice(start);
}

function cutStatus(r) {
  if (!r.plus || !r.selection) return "";
  const members = [...r.members.values()];
  const capable = members.filter((m) => m.plus);
  const host = members.find((m) => m.host);
  if ((!r.selection.edit && !r.selection.hash) || !host?.cut ||
      capable.some((m) => m.cut?.revision !== r.revision)) return "checking";
  const wrong = capable.some(({ cut }) =>
    !sameEpisode(r.selection, cut) ||
    Math.abs(cut.duration - host.cut.duration) > 2 ||
    (!r.selection.edit && cut.file !== host.cut.file)
  );
  if (wrong) return r.acceptCut ? "accepted" : "different";
  return members.length === capable.length ? "same" : "partial";
}

function pollState(r, m) {
  const poll = r.poll;
  if (!poll) return null;
  const finished = poll.answers.size === r.members.size;
  return {
    id: poll.id, ids: poll.ids, answered: poll.answers.has(m.id),
    count: poll.answers.size,
    // Only show which choices are new to everyone after unanimous consent.
    fresh: finished ? poll.ids.filter((id) =>
      [...poll.answers.values()].every((seen) => !seen.has(id))) : null,
  };
}

function changeQueue(r, member, m) {
  checkEpisode(m);
  // Queue entries have only a TV episode number. Do not drop an edition
  // identifier and accidentally queue a different episode.
  if (m.edit !== undefined) throw Error("Choose edited episodes on the anime page.");
  const item = r.queue.find((q) => sameEpisode(q, m));
  if (m.type === "queueAdd") {
    if (item || sameEpisode(r.selection, m))
      throw Error("This episode is already selected or in the queue.");
    if (r.queue.length >= roomLimit) throw Error("The room queue is full.");
    if (
      !member.host &&
      r.queue.filter((q) => !q.approved && q.owner === member.id).length >= 5
    )
      throw Error("Wait for the host to review your suggestions.");
    r.queue.push({
      mediaId: m.mediaId,
      episode: m.episode,
      title: displayTitle(m),
      owner: member.id,
      name: member.name,
      approved: member.host,
      votes: [member.id],
      order: r.queueOrder++,
    });
  } else if (!item) {
    throw Error("This episode is no longer in the queue.");
  } else if (m.type === "queueVote") {
    if (typeof m.value !== "boolean") throw Error("Invalid vote.");
    item.votes = item.votes.filter((id) => id !== member.id);
    if (m.value) item.votes.push(member.id);
  } else if (m.type === "queueApprove") {
    if (!member.host) throw Error("Only the host can approve suggestions.");
    item.approved = true;
  } else if (m.type === "queueFirst") {
    if (!member.host || !member.plus) throw Error("Only the host can choose the next episode.");
    item.approved = true;
    item.order = Math.min(...r.queue.map((q) => q.order)) - 1;
    r.manualOrder = true;
  } else if (m.type === "queueRemove") {
    if (!member.host && (item.approved || item.owner !== member.id))
      throw Error("Only the host can remove this episode.");
    r.queue.splice(r.queue.indexOf(item), 1);
  }
  if (m.type === "queueRemove" && r.poll?.ids.includes(m.mediaId)) r.poll = null;
  sortQueue(r);
}

export function createTogetherServer() {
  const rooms = new Map();
  const companion = createCompanion();
  const http = createServer((req, res) => {
    if (serveRemote(req, res)) return;
    res.writeHead(req.url === "/health" ? 200 : 404, {
      "Content-Type": "text/plain",
      "Cache-Control": "no-store",
    });
    res.end(req.url === "/health" ? "Nen Watch together\n" : "Not found\n");
  });
  const wss = new WebSocketServer({
    server: http,
    maxPayload: 4096,
    perMessageDeflate: false,
    verifyClient: allowClient,
  });
  const send = (s, value) => {
    if (s.readyState === WebSocket.OPEN) {
      if (s.bufferedAmount > 65536) s.terminate();
      else s.send(JSON.stringify(value));
    }
  };
  const chat = (r, name, text, system = false) => {
    if (!r.chatEnabled) return;
    const message = { id: randomUUID(), name, text, system };
    r.chat.push(message);
    r.chat = r.chat.slice(-100);
    for (const peer of r.members.keys()) send(peer, { type: "chat", message });
  };
  const position = (r) =>
    r.position +
    (!r.paused ? (Math.max(0, Date.now() - r.at) / 1000) * r.playbackRate : 0);
  const freeze = (r) => {
    r.position = position(r);
    r.at = Date.now();
    r.paused = true;
  };
  // Share only watched items. No invite, session identity or source goes into history.
  const remember = (r, completed) => {
    if (!r.played || !r.selection) return;
    const { mediaId, episode } = r.selection;
    r.watchHistory = [
      {
        mediaId,
        episode,
        title: r.title,
        ...(r.selection.edit ? { edit: r.selection.edit } : {}),
        position: completed ? 0 : Math.min(position(r), 86400),
        completed,
      },
      ...r.watchHistory.filter((h) => !sameEpisode(h, r.selection)),
    ].slice(0, roomLimit);
    r.played = false;
  };
  const broadcast = (r) => {
    const state = {
      code: r.code,
      members: [...r.members.values()].map((m) => ({
        id: m.id,
        name: m.name,
        ready: m.ready,
        error: m.error,
        buffering: m.buffering,
        confirmed: m.confirmed,
        roomTools: m.roomTools,
      })),
      selection: r.selection,
      playbackRate: r.playbackRate,
      chatEnabled: r.chatEnabled,
      allowPause: r.allowPause,
      paused: r.paused,
      waiting: r.wantPlay && r.paused,
      position: position(r),
      at: Math.max(Date.now(), r.at),
      revision: r.revision,
    };
    const tools = {
      queue: r.queue,
      watchHistory: r.watchHistory,
      readyCheck: r.readyCheck,
      bufferingProtection: r.bufferingProtection,
    };
    const plus = r.plus && {
      roomPlus: true,
      manualOrder: r.manualOrder,
      allUpdated: [...r.members.values()].every((v) => v.plus),
      cutStatus: cutStatus(r),
    };
    for (const [s, m] of r.members)
      send(s, {
        type: "state",
        ...state,
        ...(m.roomTools ? tools : {}),
        ...(m.roomTools && !m.plus ? { watchHistory: r.watchHistory.filter((p) => !p.edit) } : {}),
        ...(m.plus ? { ...plus, poll: pollState(r, m) } : {}),
        self: m.id,
        host: m.host,
      });
  };
  const gate = (r) => {
    if (
      r.wantPlay &&
      (r.selection?.hash || r.selection?.edit) &&
      !["different", "checking"].includes(cutStatus(r)) &&
      [...r.members.values()].every(
        (m) =>
          (!r.readyCheck || m.confirmed) &&
          (m.ready || (!r.bufferingProtection && m.loaded && m.buffering)),
      )
    ) {
      if (r.paused) {
        r.at = Date.now() + 800;
        r.paused = false;
        r.played = true;
        chat(r, "System", "Playback started.", true);
      }
    } else if (!r.paused) {
      freeze(r);
      chat(r, "System", "Playback paused while someone loads.", true);
    }
  };
  const leave = (s) => {
    const r = s.room;
    if (!r) return;
    s.room = undefined;
    const member = r.members.get(s);
    r.members.delete(s);
    r.poll = null;
    r.acceptCut = false;
    if (member?.host) {
      rooms.delete(r.code);
      for (const peer of r.members.keys()) {
        peer.room = undefined;
        send(peer, { type: "ended", message: "The host left the session." });
      }
      r.members.clear();
    } else {
      for (const item of r.queue)
        item.votes = item.votes.filter((id) => id !== member.id);
      sortQueue(r);
      gate(r);
      broadcast(r);
    }
  };
  wss.on("connection", (s, req) => {
    const idle = setTimeout(() => {
      if (!s.room) s.terminate();
    }, 10000);
    s.on("close", () => clearTimeout(idle));
    if (wss.clients.size > 1000) {
      s.close(1013);
      return;
    }
    s.alive = true;
    s.on("pong", () => {
      s.alive = true;
    });
    if (!isSession(req.url)) {
      clearTimeout(idle);
      return companion.connect(s, req.url === "/phone");
    }
    let credits = 30,
      creditAt = Date.now();
    const join = (r, host, roomTools, plus) => {
      if (!plus && r.selection?.edit) throw Error("Update Nen to join this edited episode.");
      r.poll = null;
      r.acceptCut = false;
      const member = {
        id: randomUUID(),
        host,
        name: host ? "Host" : `Guest ${r.nextGuest++}`,
        ready: false,
        roomTools,
        plus, cut: null,
        confirmed: !roomTools,
        loaded: false,
        buffering: false,
        error: "",
      };
      r.members.set(s, member);
      s.room = r;
      freeze(r);
      broadcast(r);
      send(s, { type: "history", messages: historyForJoin(r.chat) });
    };
    s.on("message", (raw) => {
      try {
        credits = Math.min(30, credits + (Date.now() - creditAt) / 200);
        creditAt = Date.now();
        if (--credits < 0) {
          s.terminate();
          return;
        }
        const m = JSON.parse(raw.toString());
        if (!m || typeof m !== "object" || typeof m.type !== "string")
          throw Error("Invalid request.");
        if (m.type === "ping") {
          if (!Number.isSafeInteger(m.sent) || m.sent < 0)
            throw Error("Invalid ping.");
          send(s, { type: "pong", sent: m.sent, now: Date.now() });
          return;
        }
        if (m.type === "leave") {
          leave(s);
          send(s, { type: "ended", message: "" });
          return;
        }
        if (m.type === "create" || m.type === "join") {
          // Keep this in step with togetherProtocol in the shared client.
          if (m.protocol !== undefined && m.protocol !== 1)
            throw Error(
              "This Watch together protocol is not supported. Update Nen or the session server.",
            );
          if (m.version === undefined) m.version = "legacy";
          if (
            m.version !== "legacy" &&
            (typeof m.version !== "string" ||
              m.version.length > 64 ||
              !/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/.test(
                m.version,
              ))
          )
            throw Error("Invalid app version.");
        }
        if (m.type === "create") {
          if (s.room) throw Error("Leave your current session first.");
          if (rooms.size >= 100)
            throw Error("All sessions are busy. Try again later.");
          const code = randomBytes(18).toString("base64url");
          const r = {
            code,
            protocol: m.protocol,
            version: m.version,
            roomTools: m.roomTools === true,
            plus: m.roomPlus === true && m.roomTools === true,
            manualOrder: m.roomPlus === true && m.roomTools === true,
            members: new Map(),
            nextGuest: 1,
            selection: null,
            revision: 0,
            playbackRate: 1,
            allowPause: false,
            bufferingProtection: true,
            readyCheck: false,
            queue: [],
            queueOrder: 0,
            watchHistory: [],
            played: false,
            title: "",
            chatEnabled: true,
            paused: true,
            wantPlay: false,
            position: 0,
            at: Date.now(),
            chat: [],
            created: Date.now(),
          };
          rooms.set(code, r);
          join(r, true, r.roomTools, r.plus);
          return;
        }
        if (m.type === "join") {
          if (s.room) throw Error("Leave your current session first.");
          const r = typeof m.code === "string" && rooms.get(m.code);
          if (!r) throw Error("Session not found. Check the code.");
          if (m.protocol !== r.protocol)
            throw Error(
              "This session requires a compatible Watch together protocol. Update Nen on both devices.",
            );
          // Old clients do not declare compatibility. Preserve their exact-version rule.
          if (m.protocol === undefined && m.version !== r.version)
            throw Error(
              "These older builds require the same Nen version. Update both devices to use compatible builds.",
            );
          if (r.members.size >= 10)
            throw Error("This session is full (10 people).");
          join(r, false, r.roomTools && m.roomTools === true, r.plus && m.roomPlus === true && m.roomTools === true);
          return;
        }
        const r = s.room,
          member = r?.members.get(s);
        if (!r || !member) throw Error("Join a session first.");
        if (m.type === "chat") {
          if (!r.chatEnabled) throw Error("Chat is disabled by the host.");
          if (
            typeof m.text !== "string" ||
            !m.text.isWellFormed() ||
            !m.text.trim() ||
            m.text.length > 500
          )
            throw Error("Messages must have 1 to 500 characters.");
          chat(r, member.name, m.text.trim());
          return;
        }
        if (
          ["queueAdd", "queueRemove", "queueVote", "queueApprove", "queueFirst"].includes(
            m.type,
          )
        ) {
          if (!member.roomTools)
            throw Error("Update Nen to use the room queue.");
          changeQueue(r, member, m);
        } else if (m.type === "queueOrder") {
          if (!member.host || !member.plus || typeof m.manual !== "boolean")
            throw Error("Only the host can set the queue order.");
          r.manualOrder = m.manual;
          sortQueue(r);
        } else if (m.type === "pollStart") {
          if (!member.host || !member.plus || r.poll || r.members.size < 2 ||
              ![...r.members.values()].every((v) => v.plus))
            throw Error("A poll needs two or more updated players.");
          const ids = [...new Set(r.queue.map((q) => q.mediaId))].slice(0, 6);
          if (!ids.length) throw Error("Add titles to the queue first.");
          r.poll = { id: randomUUID(), ids, answers: new Map() };
        } else if (m.type === "pollAnswer" || m.type === "pollStop") {
          if (!r.poll || r.poll.id !== m.id || !member.plus) throw Error("This poll has ended.");
          if (m.type === "pollStop") r.poll = null;
          else {
            if (!Array.isArray(m.seen) || m.seen.length > r.poll.ids.length ||
                m.seen.some((id) => !r.poll.ids.includes(id)) || r.poll.answers.has(member.id))
              throw Error("Invalid poll reply.");
            r.poll.answers.set(member.id, new Set(m.seen));
          }
        } else if (m.type === "cut") {
          if (!member.plus || !r.selection || m.revision !== r.revision) return;
          checkEpisode(m);
          if (typeof m.edit !== "string" || !/^[a-z0-9.-]{0,80}$/.test(m.edit) ||
              !Number.isFinite(m.duration) || m.duration < 0.1 || m.duration > 86400 ||
              !(Number.isSafeInteger(m.file) && m.file >= 0 && m.file <= 1000000))
            throw Error("Invalid version check.");
          // A seek needs fresh reports, but the host's decision still
          // applies when everyone comes back with the same files.
          const prior = member.cut;
          if (!sameEpisode(prior, m) || prior.file !== m.file || prior.duration !== m.duration)
            r.acceptCut = false;
          member.cut = {
            revision: r.revision, mediaId: m.mediaId, episode: m.episode,
            edit: m.edit, duration: m.duration, file: m.file,
          };
        } else if (m.type === "acceptCut") {
          if (!member.host || !member.plus || m.revision !== r.revision || cutStatus(r) !== "different")
            throw Error("Only the host can accept different versions.");
          r.acceptCut = true;
        } else if (m.type === "select" || m.type === "queuePlay") {
          if (!member.host) throw Error("Only the host can choose an episode.");
          checkEpisode(m);
          if (m.edit !== undefined && (typeof m.edit !== "string" ||
              !/^[a-z0-9.-]{1,80}$/.test(m.edit) || (m.mediaId !== 21 && m.mediaId !== 269) ||
              ![...r.members.values()].every((v) => v.plus)))
            throw Error("Everyone needs a compatible version of Nen for edits.");
          const queued = r.queue.find((q) => sameEpisode(q, m));
          if (m.type === "queuePlay" && (!queued || m.revision !== r.revision))
            throw Error("The queue changed. Select the episode again.");
          const title = m.type === "queuePlay" ? queued.title : displayTitle(m);
          const start =
            m.type === "select" && m.position !== undefined ? m.position : 0;
          if (!Number.isFinite(start) || start < 0 || start > 86400)
            throw Error("Invalid resume position.");
          freeze(r);
          remember(r, false);
          if (queued) r.queue.splice(r.queue.indexOf(queued), 1);
          r.poll = null;
          r.acceptCut = false;
          r.position = start;
          r.title = title;
          r.wantPlay = true;
          r.revision++;
          r.selection = { mediaId: m.mediaId, episode: m.episode, hash: null,
            ...(m.edit ? {edit: m.edit} : {}) };
          chat(
            r,
            "System",
            `Host selected episode ${m.episode}. Waiting for everyone to load.`,
            true,
          );
          for (const v of r.members.values()) {
            v.ready = false;
            v.error = "";
            v.confirmed = !v.roomTools;
            v.cut = null;
            v.loaded = v.buffering = false;
          }
        } else if (m.type === "completed") {
          if (!member.host || !r.selection || m.revision !== r.revision)
            throw Error("Only the host can finish the current episode.");
          freeze(r);
          r.wantPlay = false;
          remember(r, true);
        } else if (m.type === "source") {
          if (
            !member.host ||
            !r.selection ||
            m.revision !== r.revision ||
            r.selection.edit ||
            typeof m.hash !== "string" ||
            !/^[a-f0-9]{40}$/i.test(m.hash)
          )
            throw Error("Invalid source.");
          if (!r.selection.hash) r.selection.hash = m.hash.toLowerCase();
        } else if (m.type === "ready") {
          if (!r.selection || m.revision !== r.revision) return;
          if (
            typeof m.ready !== "boolean" ||
            (m.buffering !== undefined && typeof m.buffering !== "boolean") ||
            (m.error !== undefined &&
              (typeof m.error !== "string" || !m.error.isWellFormed() || m.error.length > 200))
          )
            throw Error("Invalid readiness.");
          member.error = m.error || "";
          member.ready = m.ready && !member.error;
          member.buffering =
            !m.ready &&
            !member.error &&
            (m.buffering === true || (!member.roomTools && member.loaded));
          if (member.ready) member.loaded = true;
          if (member.error) member.loaded = false;
        } else if (m.type === "confirmReady") {
          if (!r.selection || m.revision !== r.revision) return;
          if (!r.readyCheck || !member.ready)
            throw Error("Wait for the video to load before confirming.");
          member.confirmed = true;
        } else if (
          m.type === "readyCheck" ||
          m.type === "bufferingProtection"
        ) {
          if (!member.host || typeof m.value !== "boolean")
            throw Error("Only the host can change this setting.");
          if (m.type === "readyCheck" && m.value && !r.readyCheck) {
            for (const v of r.members.values()) v.confirmed = !v.roomTools;
          }
          r[m.type] = m.value;
        } else if (m.type === "chatEnabled") {
          if (!member.host || typeof m.value !== "boolean")
            throw Error("Only the host can enable or disable chat.");
          r.chatEnabled = m.value;
        } else if (m.type === "allowPause") {
          if (!member.host || typeof m.value !== "boolean")
            throw Error("Only the host can change this setting.");
          r.allowPause = m.value;
        } else if (m.type === "pause") {
          if (!member.host && !r.allowPause)
            throw Error("Only the host can pause or resume.");
          if (typeof m.value !== "boolean") throw Error("Invalid pause state.");
          if (m.value && r.wantPlay)
            chat(r, "System", `${member.name} paused playback.`, true);
          r.wantPlay = !m.value;
          if (m.value) freeze(r);
        } else if (m.type === "speed") {
          if (!member.host)
            throw Error("Only the host can change playback speed.");
          if (!Number.isFinite(m.value) || m.value < 0.25 || m.value > 4)
            throw Error("Invalid playback speed.");
          r.position = position(r);
          r.at = Math.max(Date.now(), r.at);
          r.playbackRate = m.value;
        } else if (m.type === "seek") {
          if (!member.host) throw Error("Only the host can seek.");
          if (
            !r.selection ||
            !Number.isFinite(m.position) ||
            m.position < 0 ||
            m.position > 86400
          )
            throw Error("Invalid time.");
          freeze(r);
          r.position = m.position;
          r.revision++;
          for (const v of r.members.values()) {
            v.ready = false;
            v.loaded = v.buffering = false;
          }
        } else throw Error("Unknown request.");
        gate(r);
        broadcast(r);
      } catch (e) {
        send(s, { type: "error", message: e.message });
      }
    });
    s.on("close", () => leave(s));
    s.on("error", () => {});
  });
  const timer = setInterval(() => {
    companion.tick();
    for (const s of wss.clients) {
      if (!s.alive) s.terminate();
      else {
        s.alive = false;
        s.ping();
      }
    }
    for (const r of rooms.values()) {
      if (Date.now() - r.created > 12 * 3600000)
        for (const s of r.members.keys()) s.close(1000, "Session expired.");
      else broadcast(r);
    }
  }, 5000);
  timer.unref();
  return {
    http,
    close: async () => {
      clearInterval(timer);
      for (const s of wss.clients) s.terminate();
      await new Promise((resolve) => wss.close(resolve));
      await new Promise((resolve) => http.close(resolve));
      await companion.flush();
    },
  };
}
if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const server = createTogetherServer();
  server.http.listen(Number(process.env.PORT || 8090), "0.0.0.0");
  for (const signal of ["SIGTERM", "SIGINT"])
    process.on(signal, () => {
      void server.close().then(() => process.exit(0));
    });
}
