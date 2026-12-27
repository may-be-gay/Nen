import assert from "node:assert/strict";
import { once } from "node:events";
import { test } from "node:test";
import { WebSocket } from "ws";
import { createTogetherServer } from "./server.mjs";

async function session(t) {
  const service = createTogetherServer();
  t.after(() => service.close());
  service.http.listen(0, "127.0.0.1");
  await once(service.http, "listening");
  const url = `ws://127.0.0.1:${service.http.address().port}/session`;

  async function connect(code, roomTools = true) {
    const socket = new WebSocket(url);
    await once(socket, "open");
    const send = (msg) => socket.send(JSON.stringify(msg));
    function receive(kind, condition = () => true) {
      return new Promise((resolve, reject) => {
        const timeout = setTimeout(() => {
          socket.off("message", listener);
          reject(new Error(`Did not receive ${kind}`));
        }, 2000);
        function listener(data) {
          const message = JSON.parse(data.toString());
          if (message.type !== kind || !condition(message)) return;
          clearTimeout(timeout);
          socket.off("message", listener);
          resolve(message);
        }
        socket.on("message", listener);
      });
    }
    async function request(msg, condition) {
      // Drain broadcasts from a different socket before reading the response.
      socket.ping();
      await once(socket, "pong");
      const result = receive("state", condition);
      send(msg);
      return result;
    }
    async function blocked(msg) {
      const result = receive("error");
      send(msg);
      await result;
    }
    const initial = await request({
      type: code ? "join" : "create",
      code,
      protocol: 1,
      roomTools,
    });
    return { socket, initial, receive, send, request, blocked };
  }
  const host = await connect();
  const guest = await connect(host.initial.code);
  return { host, guest, connect };
}

const first = { mediaId: 21, episode: 1, title: "Test" };
const second = { mediaId: 21, episode: 2, title: "Test" };
const source = { type: "source", hash: "a".repeat(40) };

test("queue votes, ownership, host approval, duplicate and stale selections", async (t) => {
  const { host, guest } = await session(t);
  const add = { type: "queueAdd" };
  const suggestion = host.receive("state", (r) => r.queue.length === 1);
  guest.send({ ...add, ...second, approved: true, votes: ["forged"] });
  const r = await suggestion;
  assert.equal(r.queue[0].approved, false);
  assert.deepEqual(r.queue[0].votes, [guest.initial.self]);
  await guest.blocked({ ...add, ...second });
  await guest.blocked({ ...add, ...first, title: "x\n" });
  await guest.blocked({ ...add, ...first, mediaId: 2 ** 35 });
  await guest.blocked({ type: "queueApprove", ...second });
  await guest.blocked({ type: "queuePlay", ...second, revision: r.revision });
  await host.request({ ...add, ...first });
  await guest.blocked({ type: "queueRemove", ...first });
  const vote = { type: "queueVote", ...first, value: true };
  await guest.request(vote);
  const votes = await guest.request(vote);
  assert.deepEqual(
    votes.queue.map((q) => q.episode),
    [1, 2],
  );
  assert.equal(votes.queue[0].votes.length, 2);
  const reset = await guest.request({ ...vote, value: false });
  assert.deepEqual(
    reset.queue.map((q) => q.episode),
    [2, 1],
  );
  await host.request({ type: "queueApprove", ...second });
  await guest.blocked({ type: "queueRemove", ...second });
  const item = { type: "queuePlay", ...second, revision: r.revision };
  const playing = await host.request(item);
  assert.equal(playing.selection.episode, 2);
  assert.equal(playing.queue.length, 1);
  await host.blocked({ ...item, ...first });
  await host.request({ type: "queueRemove", ...first });
  await guest.request({ ...add, ...first });
  const left = host.receive("state", (room) => room.members.length === 1);
  guest.socket.close();
  assert.equal((await left).queue[0].votes.length, 0);
});

test("ready checks wait for confirmations, buffering respects the host's setting", async (t) => {
  const { host, guest } = await session(t);
  const toggle = { type: "readyCheck", value: true };
  const disable = { type: "bufferingProtection", value: false };
  await guest.blocked(toggle);
  await guest.blocked(disable);
  await host.request(toggle);
  await host.request(disable);
  const r = await host.request({ type: "select", ...first });
  const { revision } = r;
  const ready = { type: "ready", ready: true, revision };
  const stalled = { ...ready, ready: false, buffering: true };
  const confirm = { type: "confirmReady", revision };
  await host.request({ ...source, revision });
  await guest.blocked(confirm);
  const error = await guest.request({ ...ready, error: "Load failed." });
  assert.equal(
    error.members.find((m) => m.id === guest.initial.self).ready,
    false,
  );
  await guest.blocked(confirm);
  await host.request(ready);
  await host.request(confirm);
  assert.equal((await guest.request(stalled)).paused, true);
  assert.equal((await guest.request(ready)).waiting, true);
  assert.equal((await guest.request(confirm)).paused, false);
  assert.equal((await guest.request(stalled)).paused, false);
  assert.equal((await host.request({ ...disable, value: true })).waiting, true);
  assert.equal((await guest.request(ready)).paused, false);
  const seek = await host.request({ type: "seek", position: 55 });
  assert.equal(seek.waiting, true);
  assert.ok(seek.members.every((m) => !m.ready && m.confirmed));
  const next = await host.request({ type: "select", ...second });
  assert.ok(next.members.every((m) => !m.ready && !m.confirmed));
  const left = host.receive("state", (state) => state.members.length === 1);
  guest.socket.close();
  await left;
  await host.request({ ...source, revision: next.revision });
  await host.request({ ...ready, revision: next.revision });
  assert.equal(
    (await host.request({ ...confirm, revision: next.revision })).paused,
    false,
  );
});

test("history never contains a source or code, resume is host-only and legacy guests can still load", async (t) => {
  const { host, guest, connect } = await session(t);
  const code = host.initial.code;
  const legacy = await connect(code, false);
  assert.equal(legacy.initial.queue, undefined);
  assert.equal(legacy.initial.watchHistory, undefined);
  await host.request({ type: "readyCheck", value: true });
  const select = { ...first, type: "select", position: 90 };
  await guest.blocked(select);
  await host.blocked({ ...select, position: -1 });
  await host.blocked({ ...select, position: 90000 });
  const { revision } = await host.request(select);
  await host.request({ ...source, revision });
  const ready = { type: "ready", ready: true, revision };
  const confirm = { type: "confirmReady", revision };
  await host.request(ready);
  await host.request(confirm);
  await guest.request(ready);
  await guest.request(confirm);
  const active = await legacy.request(ready);
  assert.equal(active.paused, false);
  assert.equal(active.position, 90);
  await host.request({ type: "pause", value: true });
  const next = await host.request({ type: "select", ...second });
  assert.deepEqual(next.watchHistory, [
    { ...first, position: 90, completed: false },
  ]);
  const late = await connect(code);
  assert.deepEqual(late.initial.watchHistory, next.watchHistory);
  await guest.blocked({ type: "completed", revision: next.revision });
  const resumed = await host.request({
    ...next.watchHistory[0],
    type: "select",
  });
  assert.equal(resumed.position, 90);
  assert.equal(resumed.selection.hash, null);
  assert.equal(resumed.watchHistory.length, 1);
  await host.request({ type: "readyCheck", value: false });
  await host.request({ ...source, revision: resumed.revision });
  for (const peer of [host, guest, late, legacy])
    await peer.request({ ...ready, revision: resumed.revision });
  const done = await host.request({
    type: "completed",
    revision: resumed.revision,
  });
  assert.deepEqual(done.watchHistory, [
    { ...first, position: 0, completed: true },
  ]);
  assert.equal(done.paused, true);
});

test("a legacy host keeps the queue hidden for newer guests", async (t) => {
  const { connect } = await session(t);
  const old = await connect(undefined, false);
  const guest = await connect(old.initial.code);
  assert.equal(guest.initial.queue, undefined);
  await guest.blocked({ type: "queueAdd", ...first });
});
