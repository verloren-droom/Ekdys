import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { openSync, readFileSync } from "node:fs";
import { request } from "node:https";
import { createInterface } from "node:readline/promises";
import { ReadStream } from "node:tty";
import { createDataRequest, parseWidgetSnapshot, parseDataResult } from "../../../../sdk/ts/dist/ekdys-sdk.js";

const { origin, root, subjects, credentials } = JSON.parse(readFileSync(0, "utf8"));
const endpoint = new URL(origin);
assert.equal(origin, `https://${endpoint.host}`);
assert.match(endpoint.port, /^[1-9][0-9]{0,4}$/u);
const address = endpoint.hostname.split(".").map(Number);
assert.equal(address.length, 4);
assert.ok(address.every(octet => Number.isInteger(octet) && octet >= 0 && octet <= 255));
assert.ok(address[0] === 10 ||
  address[0] === 172 && address[1] >= 16 && address[1] <= 31 ||
  address[0] === 192 && address[1] === 168);
const ca = readFileSync(root, "utf8");
const socketUrl = new URL("/ws", origin);
socketUrl.protocol = "wss:";

// Use Node's frame codec with the reference protocol's native HTTPS upgrade.
// Only this test origin, cookie and RFC 6455 handshake fields are sent.
const dispatcher = {
  dispatch(options, handler) {
    assert.equal(options.origin, origin);
    assert.equal(options.path, "/ws");
    assert.equal(options.upgrade, "websocket");
    const headers = { Connection: "Upgrade", Upgrade: "websocket" };
    for (const [name, value] of Object.entries(options.headers)) {
      if (["cookie", "sec-websocket-key", "sec-websocket-version"].includes(name)) headers[name] = value;
    }
    const upgrade = request(new URL("/ws", origin), {
      ca, family: 4, minVersion: "TLSv1.3", agent: false, headers,
    });
    upgrade.setTimeout(4000, () => upgrade.destroy(new Error("reference_upgrade_timeout")));
    upgrade.on("error", error => handler.onError(error));
    upgrade.on("response", response => {
      response.resume();
      handler.onError(new Error(`reference_upgrade_rejected_${response.statusCode}`));
    });
    upgrade.on("upgrade", (response, socket, buffered) => {
      socket.setTimeout(0);
      if (buffered.length) socket.unshift(buffered);
      socket.pause();
      handler.onUpgrade(response.statusCode, response.rawHeaders.map(value => Buffer.from(value)), socket);
      socket.resume();
    });
    handler.onConnect(reason => upgrade.destroy(reason));
    upgrade.end();
    return true;
  },
};

function login(credential) {
  return new Promise((resolve, reject) => {
    const body = JSON.stringify({ credential });
    const connection = request(new URL("/session", origin), {
      ca, family: 4, minVersion: "TLSv1.3", method: "POST", agent: false,
      headers: { "Content-Type": "application/json", "Content-Length": body.length },
    }, response => {
      response.on("error", reject);
      response.on("end", () => {
        const cookie = response.headers["set-cookie"]?.[0]?.split(";")[0];
        if (response.statusCode !== 200 || !/^__Host-ekdys_session=[0-9a-f]{64}$/u.test(cookie ?? "")) {
          reject(new Error("reference_login_rejected"));
        } else {
          resolve(cookie);
        }
      });
      response.resume();
    });
    connection.setTimeout(4000, () => connection.destroy(new Error("reference_login_timeout")));
    connection.on("error", reject);
    connection.end(body);
  });
}

async function connect(index) {
  const cookie = await login(credentials[index]);
  const socket = new WebSocket(socketUrl, { headers: { cookie }, dispatcher });
  function next() {
    const lifetime = new AbortController();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("chat_reply_timeout")), 4000);
      const signal = lifetime.signal;
      socket.addEventListener("message", event => resolve(event.data), { signal });
      socket.addEventListener("error", event => reject(event.error ?? new Error("chat_socket_failed")), { signal });
      socket.addEventListener("close", () => reject(new Error("chat_socket_closed")), { signal });
      signal.addEventListener("abort", () => clearTimeout(timer), { once: true });
    }).finally(() => lifetime.abort());
  }
  try {
    const snapshot = JSON.parse(await next());
    assert.equal(snapshot.kind, "snapshot");
    let requestId = snapshot.requestFloor;
    return {
      close: () => socket.close(),
      async call(operation, fields = {}) {
        const id = ++requestId;
        const command = { ...fields, operation };
        if (!Object.hasOwn(command, "group") && operation !== "friend_list" && operation !== "friend_request_count" &&
            operation !== "conversation_list" && command.peer === undefined) {
          command.peer = `user:${subjects[1 - index]}`;
        }
        const body = createDataRequest({ id, revision: snapshot.revision, inputRevision: snapshot.inputRevision, action: "chat", value: JSON.stringify(command) });
        const received = next();
        socket.send(body);
        const result = parseDataResult(await received);
        assert.equal(result.id, id);
        if (typeof result.value !== "string") return result;
        // This signed-subject fixture has no account directory. The ordinary
        // account and administrator regressions cover actual name resolution.
        const { accountNameRefs = [], accountHistoryRefs = [], ...value } = JSON.parse(result.value);
        const references = [...accountNameRefs, ...accountHistoryRefs];
        assert(references.length <= 20 && references.every(id => /^user:[a-f0-9]{32}$/.test(id)));
        return { ...result, value: JSON.stringify(value) };
      },
    };
  } catch (error) {
    socket.close();
    throw error;
  }
}

function verify(result, status, body) {
  assert.equal(result.status, status, result.code);
  assert.equal(result.operation, "transform");
  assert.deepEqual(JSON.parse(result.value), body);
}

function verifySent(result, status, sequence, text) {
  const { sentAt } = JSON.parse(result.value);
  assert(Number.isSafeInteger(sentAt) && sentAt > 0 && sentAt <= Date.now(), "Invalid send time");
  verify(result, status, { status: "sent", sequence, sentAt, ...(text === undefined ? {} : { text }) });
  return sentAt;
}

function verifyMessageDetails(result, expected) {
  assert.equal(result.status, "read");
  assert.equal(result.operation, "transform");
  const value = JSON.parse(result.value);
  const messages = Object.hasOwn(value, "lastMessage") ? [value.lastMessage] : value.messages ?? [value];
  for (const message of messages) {
    if (message === null) continue;
    const { sentAt } = message;
    assert(Number.isSafeInteger(sentAt) && sentAt > 0 && sentAt <= Date.now(), "Invalid send time");
    delete message.sentAt;
  }
  assert.deepEqual(value, expected);
}

const originalMarker = "合成测试消息 🌿 s\u200bpam";
const defaultAttachments = { formatMask: 191, maxBytes: 2 ** 30, maxCount: 4 };
const marker = "合成测试消息 🌿 *****";
const originalGroupMessage = "Hello Ｓｐａｍ";
const groupMessage = "Hello ****";
const token = index => index.toString(16).padStart(32, "0");
const user = index => `user:${subjects[index]}`;
const peerEntry = (index, friendship) => ({
  key: `peer:${subjects[index]}`, peer: user(index), pinned: false, muted: false,
  ...(friendship === undefined ? {} : { friendship }),
});
const message = (sequence, index, text) => ({ sequence, sender: user(index), text });
const reading = (readThrough, unreadCount, lastReadByPeer) => ({ readThrough, unreadCount, lastReadByPeer });
const group = "d".repeat(32);
const groupName = "项目讨论";
const member = (index, role) => ({ id: user(index), role });
const roster = (role, members) => ({ status: "member", name: groupName, role, members });

async function friendship(alice, bob) {
  verify(await alice.call("friend_list", { after: null }), "read", { entries: [], nextAfter: null });
  verify(await alice.call("friend_request_count"), "read", { incoming: 0 });
  const request = await alice.call("friend_request");
  verify(request, "committed", { status: "outgoing", invitation: 1 });
  assert.equal((await alice.call("open")).status, "rejected");
  verify(await alice.call("friend_request"), "read", { status: "outgoing", invitation: 1 });
  verify(await bob.call("friend_request"), "read", { status: "incoming", invitation: 1 });
  verify(await alice.call("friend_request_count"), "read", { incoming: 0 });
  verify(await bob.call("friend_request_count"), "read", { incoming: 1 });
  assert.equal((await alice.call("friend_request_count", { peer: user(1) })).status, "rejected");
  verify(await bob.call("friend_list", { after: null }), "read", {
    entries: [{ peer: user(0), status: "incoming", invitation: 1 }], nextAfter: null,
  });
  for (const [client, filter, peer] of [[alice, "outgoing", user(1)], [bob, "incoming", user(0)]]) {
    verify(await client.call("friend_list", { after: null, status: filter }), "read", {
      entries: [{ peer, status: filter, invitation: 1 }], nextAfter: null,
    });
    verify(await client.call("friend_list", { after: null, status: "friend" }), "read", {
      entries: [], nextAfter: null,
    });
  }
  for (const filter of ["none", null, true]) {
    assert.equal((await alice.call("friend_list", { after: null, status: filter })).status, "rejected");
  }
  assert.equal((await alice.call("friend_accept", { invitation: 1 })).status, "rejected");
  assert.equal((await bob.call("friend_cancel", { invitation: 1 })).status, "rejected");
  verify(await bob.call("friend_decline", { invitation: 1 }), "committed", { status: "none" });
  verify(await bob.call("friend_request_count"), "read", { incoming: 0 });
  verify(await alice.call("friend_request"), "committed", { status: "outgoing", invitation: 2 });
  assert.equal((await bob.call("friend_accept", { invitation: 1 })).status, "rejected");
  assert.equal((await alice.call("friend_cancel", { invitation: 1 })).status, "rejected");
  verify(await alice.call("friend_list", { after: null, status: "outgoing" }), "read", {
    entries: [{ peer: user(1), status: "outgoing", invitation: 2 }], nextAfter: null,
  });
  verify(await alice.call("friend_cancel", { invitation: 2 }), "committed", { status: "none" });
  verify(await alice.call("friend_list", { after: null, status: "outgoing" }), "read", {
    entries: [], nextAfter: null,
  });
  verify(await bob.call("friend_list", { after: null, status: "incoming" }), "read", {
    entries: [], nextAfter: null,
  });
  verify(await alice.call("friend_request"), "committed", { status: "outgoing", invitation: 3 });
  verify(await bob.call("friend_accept", { invitation: 3 }), "committed", { status: "friend", friendship: 3 });
  assert.equal((await alice.call("friend_cancel", { invitation: 3 })).status, "rejected");
  verify(await alice.call("friend_status"), "read", { status: "friend", friendship: 3 });
  for (const [client, index] of [[alice, 1], [bob, 0]]) {
    verify(await client.call("friend_list", { after: null, status: "friend" }), "read", {
      entries: [{ peer: user(index), status: "friend", friendship: 3 }], nextAfter: null,
    });
    verify(await client.call("conversation_list", { after: null }), "read", {
      entries: [peerEntry(index, 3)], nextAfter: null,
    });
  }
  assert.equal((await alice.call("friend_remove")).status, "rejected");
  verify(await alice.call("friend_remove", { friendship: 3 }), "committed", { status: "none" });
  verify(await bob.call("friend_status"), "read", { status: "none" });
  for (const client of [alice, bob]) {
    verify(await client.call("friend_list", { after: null, status: "friend" }), "read", {
      entries: [], nextAfter: null,
    });
    verify(await client.call("conversation_list", { after: null }), "read", {
      entries: [], nextAfter: null,
    });
  }
  verify(await bob.call("friend_request"), "committed", { status: "outgoing", invitation: 4 });
  assert.equal((await alice.call("friend_remove", { friendship: 4 })).status, "rejected");
  verify(await alice.call("friend_accept", { invitation: 4 }), "committed", { status: "friend", friendship: 4 });
  assert.equal((await alice.call("friend_remove", { friendship: 3 })).status, "rejected");
  verify(await alice.call("friend_list", { after: null, status: "friend" }), "read", {
    entries: [{ peer: user(1), status: "friend", friendship: 4 }], nextAfter: null,
  });
  assert.equal((await alice.call("history", { before: null })).status, "rejected");
  console.log("chat_tls_friends_ok");
}

async function groupChat(alice, bob) {
  const a = member(0, "owner");
  const b = member(1, "member");
  const welcome = "Welcome @" + b.id.slice(5);
  assert.equal((await alice.call("group_create", { group, name: "\u200b" })).status, "rejected");
  verify(await alice.call("group_create", { group, name: groupName }), "committed", roster("owner", [a]));
  verify(await alice.call("group_create", { group, name: groupName }), "read", roster("owner", [a]));
  assert.equal((await bob.call("group_status", { group })).status, "rejected");
  verifySent(await alice.call("send", { group, token: token(1), text: "Before joining" }), "committed", 1);
  verify(await alice.call("group_invite", { group, peer: b.id }), "committed", { status: "invited", invitation: 1 });
  verify(await bob.call("group_status", { group }), "read", { status: "invited", name: groupName, invitation: 1 });
  assert.equal((await bob.call("history", { group, before: null })).status, "rejected");
  assert.equal((await bob.call("send", { group, token: token(1), text: "Pending" })).status, "rejected");
  assert.equal((await alice.call("group_cancel", { group, peer: b.id })).status, "rejected");
  verify(await alice.call("group_cancel", { group, peer: b.id, invitation: 1 }), "committed", { status: "cancelled" });
  verify(await alice.call("group_invite", { group, peer: b.id }), "committed", { status: "invited", invitation: 2 });
  assert.equal((await alice.call("group_cancel", { group, peer: b.id, invitation: 1 })).status, "rejected");
  verify(await bob.call("group_status", { group }), "read", { status: "invited", name: groupName, invitation: 2 });
  assert.equal((await bob.call("group_accept", { group, invitation: 1 })).status, "rejected");
  verify(await bob.call("group_decline", { group, invitation: 2 }), "committed", { status: "declined" });
  verify(await alice.call("group_invite", { group, peer: b.id }), "committed", { status: "invited", invitation: 3 });
  verify(await bob.call("group_accept", { group, invitation: 3 }), "committed", roster("member", [a, b]));
  verify(await bob.call("sync", { group, after: 0 }), "read", { messages: [], cursor: 1, hasMore: false });
  assert.equal((await bob.call("history", { group, before: 1 })).status, "rejected");
  assert.equal((await bob.call("group_invite", { group, peer: "user:" + "c".repeat(32) })).status, "rejected");
  verifySent(await bob.call("send", { group, token: token(1), text: originalGroupMessage }), "committed", 2, groupMessage);
  verifySent(await bob.call("send", { group, token: token(1), text: originalGroupMessage }), "read", 2, groupMessage);
  verifySent(await alice.call("send", { group, token: token(2), text: welcome }), "committed", 3);
  verify(await bob.call("history", { group, before: null }), "read", {
    messages: [message(2, 1, groupMessage), message(3, 0, welcome)], nextBefore: null,
  });
  verifyMessageDetails(await bob.call("conversation_window", { group, before: null }), {
    ...defaultAttachments,
    messages: [message(2, 1, groupMessage), message(3, 0, welcome)],
    nextBefore: null, nextAfter: null, latestSequence: 3, readThrough: 1, unreadCount: 1, name: groupName, members: [a.id.slice(5)],
  });
  assert.equal((await bob.call("conversation_window", { group, around: 1 })).status, "rejected");
  verify(await bob.call("mark_read", { group, through: 3 }), "committed", { readThrough: 3, unreadCount: 0 });
  verify(await alice.call("group_role", { group, peer: b.id, expectedRole: "member", role: "admin" }),
    "committed", roster("owner", [a, member(1, "admin")]));
  for (const operation of ["group_remove", "group_transfer", "group_role"]) {
    const change = { group, peer: b.id, ...(operation === "group_role" ? { role: "member" } : {}) };
    assert.equal((await alice.call(operation, change)).status, "rejected");
    assert.equal((await alice.call(operation, { ...change, expectedRole: "member" })).status, "rejected");
  }
  assert.equal((await bob.call("group_remove", { group, peer: a.id, expectedRole: "member" })).status, "rejected");
  assert.equal((await bob.call("group_disband", { group })).status, "rejected");
  verify(await alice.call("group_remove", { group, peer: b.id, expectedRole: "admin" }), "committed", roster("owner", [a]));
  verify(await alice.call("send", {group,token:token(9),text:welcome}),"read",{status:"mention_unavailable"});
  assert.equal((await bob.call("conversation_window", { group, before: null })).status, "rejected");
  assert.equal((await bob.call("receipt", { group, token: token(1) })).status, "rejected");
  verify(await alice.call("group_invite", { group, peer: b.id }), "committed", { status: "invited", invitation: 4 });
  verify(await bob.call("group_accept", { group, invitation: 4 }), "committed", roster("member", [a, b]));
  verify(await bob.call("receipt", { group, token: token(1) }), "read", { status: "missing" });
  verify(await bob.call("send", { group, token: token(1), text: groupMessage }), "read",
    { status: "token_conflict" });
  const transferred = [member(0, "member"), member(1, "owner")];
  verify(await alice.call("group_transfer", { group, peer: b.id, expectedRole: "member" }),
    "committed", roster("member", transferred));
  verify(await bob.call("group_status", { group }), "read", roster("owner", transferred));
  assert.equal((await alice.call("group_disband", { group })).status, "rejected");
  console.log("chat_tls_group_ok");
}

const applicationGroup = "e".repeat(32);
const applicationGroupName = "开放申请";
const renamedGroup = "周末读书会";

async function groupApplications(alice, bob) {
  const call = (subject, operation, fields) => subject.call(operation, { group: applicationGroup, ...fields });
  const review = (peer, invitation, approved) => ({ peer, invitation, approved });
  const pending = after => call(alice, "group_pending", { after });

  assert.equal((await call(bob, "group_join_request")).status, "rejected");
  assert.equal((await call(alice, "group_create", { name: applicationGroupName })).status, "committed");
  assert.equal((await call(bob, "group_join_request")).status, "rejected");
  verify(await pending(0), "read", { joinRequestsEnabled: false, entries: [], nextAfter: null });

  verify(await call(alice, "group_join_settings", { enabled: true }), "committed", { joinRequestsEnabled: true });
  verify(await call(bob, "group_join_request"), "committed", { status: "requested", invitation: 1 });
  verify(await call(bob, "group_join_request"), "read", { status: "requested", invitation: 1 });
  verify(await call(bob, "group_status"), "read", { status: "requested", invitation: 1 });
  assert.equal((await call(bob, "conversation_preview")).status, "rejected");
  assert.equal((await call(bob, "group_pending", { after: 0 })).status, "rejected");
  assert.equal((await call(bob, "group_join_review", review(user(1), 1, true))).status, "rejected");
  assert.equal((await call(bob, "history", { before: null })).status, "rejected");
  assert.equal((await call(bob, "search", { query: "approval", before: null })).status, "rejected");
  verify(await call(alice, "group_invite", { peer: user(1) }), "read", { status: "requested", invitation: 1 });
  verify(await call(bob, "group_join_cancel", { invitation: 1 }), "committed", { status: "cancelled" });
  verify(await call(bob, "group_join_request"), "committed", { status: "requested", invitation: 2 });
  assert.equal((await call(alice, "group_join_review", review(user(1), 1, true))).status, "rejected");
  verify(await call(alice, "group_join_review", review(user(1), 2, false)), "committed", { status: "declined" });
  verify(await call(bob, "group_join_request"), "committed", { status: "requested", invitation: 3 });
  verify(await call(alice, "group_join_settings", { enabled: false }), "committed", { joinRequestsEnabled: false });
  assert.equal((await call(bob, "group_status")).status, "rejected");
  verify(await call(alice, "group_join_settings", { enabled: true }), "committed", { joinRequestsEnabled: true });
  verify(await call(bob, "group_join_request"), "committed", { status: "requested", invitation: 4 });
  assert.equal((await call(alice, "group_join_review", review(user(1), 3, true))).status, "rejected");

  const invited = Array.from({ length: 15 }, (_, i) => ({
    peer: `user:${token(i + 32)}`, invitation: i + 5, status: "invited",
  }));
  for (const { peer, invitation } of invited) {
    verify(await call(alice, "group_invite", { peer }), "committed", { status: "invited", invitation });
  }
  verify(await pending(0), "read", {
    joinRequestsEnabled: true, entries: [{ peer: user(1), invitation: 4, status: "requested" }, ...invited.slice(0, 7)],
    nextAfter: 11,
  });
  verify(await pending(11), "read", { joinRequestsEnabled: true, entries: invited.slice(7), nextAfter: null });
  verify(await call(alice, "group_join_review", review(user(1), 4, true)), "read", { status: "full" });
  verify(await call(alice, "group_cancel", { peer: invited[0].peer, invitation: invited[0].invitation }),
    "committed", { status: "cancelled" });
  verifySent(await call(alice, "send", { token: token(1), text: "Before approval" }), "committed", 1);
  verify(await call(alice, "group_join_review", review(user(1), 4, true)), "committed", { status: "approved" });
  verify(await call(bob, "history", { before: null }), "read", { messages: [], nextBefore: null });
  verify(await call(bob, "search", { query: "approval", before: null }), "read", {
    messages: [], nextBefore: null,
  });
  verify(await call(bob, "conversation_preview"), "read", {
    name: applicationGroupName, readThrough: 1, unreadCount: 0, lastMessage: null,
  });
  verify(await call(bob, "conversation_preview", { metadataOnly: true }), "read", {
    name: applicationGroupName, readThrough: 1, unreadCount: 0, lastMessageAt: null,
  });
  assert.equal((await call(bob, "group_rename", { name: renamedGroup })).status, "rejected");
  assert.equal((await call(bob, "group_join_settings", { enabled: false })).status, "rejected");
  assert.equal((await call(alice, "group_rename", { name: renamedGroup })).status, "committed");
  assert.equal((await call(alice, "group_rename", { name: renamedGroup })).status, "read");
  verifySent(await call(bob, "send", { token: token(2), text: "After approval" }), "committed", 2);
  assert.equal((await call(bob, "send", { token: token(3), text: "Hidden reply", replyTo: 1 })).status, "rejected");
  assert.equal((await call(bob, "retract", { sequence: 1 })).status, "rejected");
  assert.equal((await call(bob, "message_at", { sequence: 1 })).status, "rejected");
  const reply = { token: token(2), text: "Reply across the join boundary", replyTo: 1 };
  verifySent(await call(alice, "send", reply), "committed", 3);
  verifyMessageDetails(await call(alice, "message_at", { sequence: 3 }), {
    ...message(3, 0, reply.text), reference: { sequence: 1, sender: user(0), text: "Before approval" },
  });
  verifyMessageDetails(await call(bob, "message_at", { sequence: 3 }), message(3, 0, reply.text));
  verifyMessageDetails(await call(bob, "conversation_window", { around: 3 }), {
    ...defaultAttachments,
    messages: [message(2, 1, "After approval"), message(3, 0, reply.text)],
    nextBefore: null, nextAfter: null, latestSequence: 3, readThrough: 1, unreadCount: 1, name: renamedGroup, members: [user(0).slice(5)],
  });
  verify(await call(alice, "history", { before: null }), "read", {
    messages: [message(2, 1, "After approval"), { ...message(3, 0, reply.text), replyTo: 1 }], nextBefore: 2,
  });
  verify(await call(bob, "history", { before: null }), "read", {
    messages: [message(2, 1, "After approval"), message(3, 0, reply.text)], nextBefore: null,
  });
  verify(await call(bob, "search", { query: "ＡＰＰＲＯＶＡＬ\u200b", before: null }), "read", {
    messages: [message(2, 1, "After approval")], nextBefore: null,
  });
  verify(await call(bob, "search", { query: "reply", before: null, sender: user(0) }), "read", {
    messages: [message(3, 0, reply.text)], nextBefore: null,
  });
  assert.equal((await call(bob, "search", { query: "approval", before: 1 })).status, "rejected");
  const preview = await call(bob, "conversation_preview");
  verifyMessageDetails(preview, {
    name: renamedGroup, readThrough: 1, unreadCount: 1, lastMessage: message(3, 0, reply.text),
  });
  verify(await call(bob, "conversation_preview", { metadataOnly: true }), "read", {
    name: renamedGroup, readThrough: 1, unreadCount: 1,
    lastMessageAt: JSON.parse(preview.value).lastMessage.sentAt,
  });
  verify(await call(alice, "retract", { sequence: 1 }), "committed", { status: "retracted", sequence: 1 });
  assert.equal((await call(bob, "message_at", { sequence: 1 })).status, "rejected");
  verifyMessageDetails(await call(bob, "message_at", { sequence: 3 }), message(3, 0, reply.text));
  verifySent(await call(alice, "send", reply), "read", 3);
  console.log("chat_tls_group_applications_ok");
}

const savedGroup = { key: `group:${group}`, group, pinned: true, muted: true };

async function saveConversations(alice, bob) {
  for (const fields of [{ group }, { group, pinned: true, muted: null },
    { group, pinned: true, account: user(1) }]) {
    assert.equal((await alice.call("conversation_save", fields)).status, "rejected");
  }
  verify(await alice.call("conversation_save", { group, pinned: true }), "committed", {
    status: "saved", entry: { ...savedGroup, muted: false },
  });
  verify(await alice.call("conversation_save", { group, muted: true }), "committed", {
    status: "saved", entry: savedGroup,
  });
  verify(await alice.call("conversation_save", { group, pinned: false }), "committed", {
    status: "saved", entry: { ...savedGroup, pinned: false },
  });
  verify(await alice.call("conversation_save", { group, pinned: true }), "committed", {
    status: "saved", entry: savedGroup,
  });
  verify(await alice.call("conversation_save", { group, muted: true }), "read", {
    status: "saved", entry: savedGroup,
  });
  verify(await alice.call("conversation_save", { pinned: false }), "committed", {
    status: "saved", entry: peerEntry(1),
  });
  assert.equal((await alice.call("conversation_list", { after: null, account: user(1) })).status, "rejected");
  verify(await bob.call("conversation_list", { after: null }), "read", {
    entries: [peerEntry(0, 4)], nextAfter: null,
  });
  verify(await bob.call("conversation_save", { group, pinned: false, muted: true }), "committed", {
    status: "saved", entry: { ...savedGroup, pinned: false },
  });
  verify(await bob.call("conversation_save", { group, muted: false }), "committed", {
    status: "saved", entry: { ...savedGroup, pinned: false, muted: false },
  });
  verify(await alice.call("conversation_list", { after: null }), "read", {
    entries: [savedGroup, peerEntry(1, 4)], nextAfter: null,
  });
}

async function send(alice, bob) {
  assert.equal((await alice.call("open")).status, "rejected");
  await friendship(alice, bob);
  // Keep the friendship guard above 2 KiB with current pending requests.
  for (let index = 1; index <= 8; index++) {
    for (const [subject, target] of [[alice, index], [bob, index + 8]]) {
      assert.equal((await subject.call("friend_request", { peer: `user:${token(target)}` })).status, "committed");
    }
  }
  await groupChat(alice, bob);
  await groupApplications(alice, bob);
  assert.equal((await bob.call("history", { before: null })).status, "rejected");
  assert.equal((await bob.call("sync", { after: 0 })).status, "rejected");
  assert.equal((await bob.call("read_status")).status, "rejected");
  assert.equal((await bob.call("mark_read", { through: 0 })).status, "rejected");
  verify(await alice.call("status"), "read", { status: "none" });
  const empty = { ...defaultAttachments, messages: [], nextBefore: null, nextAfter: null, latestSequence: null, readThrough: 0, unreadCount: 0 };
  verify(await alice.call("open"), "committed", empty);
  verify(await bob.call("open"), "read", empty);
  verify(await alice.call("leave"), "committed", { status: "none" });
  assert.equal((await bob.call("open")).status, "rejected");
  verify(await alice.call("invite"), "committed", { status: "outgoing" });
  assert.equal((await alice.call("accept")).status, "rejected");
  verify(await bob.call("decline"), "committed", { status: "none" });
  verify(await alice.call("invite"), "committed", { status: "outgoing" });
  assert.equal((await bob.call("read_status")).status, "rejected");
  verify(await bob.call("accept"), "committed", { status: "active" });
  verify(await alice.call("read_status"), "read", reading(0, 0, 0));

  const simultaneous = await Promise.all([
    alice.call("send", { token: token(1), text: originalMarker }),
    bob.call("send", { token: token(1), text: "Hello" }),
  ]);
  assert.deepEqual(simultaneous.map(result => JSON.parse(result.value).sequence).sort(), [1, 2]);
  assert.ok(simultaneous.every(result => result.status === "committed"));
  const aliceSequence = JSON.parse(simultaneous[0].value).sequence;
  const sentAt = verifySent(simultaneous[0], "committed", aliceSequence, marker);
  assert.equal(verifySent(await alice.call("send", { token: token(1), text: originalMarker }), "read", aliceSequence, marker), sentAt);
  verify(await alice.call("send", { token: token(1), text: "Different" }), "read", { status: "token_conflict" });
  assert.equal(verifySent(await alice.call("receipt", { token: token(1) }), "read", aliceSequence, marker), sentAt);
  verifySent(await bob.call("send", { token: token(2), text: "Third" }), "committed", 3);
  const latest = await alice.call("history", { before: null });
  verify(latest, "read", {
    messages: [aliceSequence === 2 ? message(2, 0, marker) : message(2, 1, "Hello"), message(3, 1, "Third")],
    nextBefore: 2,
  });
  verify(await alice.call("history", { before: JSON.parse(latest.value).nextBefore }), "read", {
    messages: [aliceSequence === 1 ? message(1, 0, marker) : message(1, 1, "Hello")], nextBefore: null,
  });
  const firstSync = JSON.parse((await bob.call("sync", { after: 0 })).value);
  assert.deepEqual(firstSync, {
    messages: [aliceSequence === 1 ? message(1, 0, marker) : message(1, 1, "Hello"),
      aliceSequence === 2 ? message(2, 0, marker) : message(2, 1, "Hello")],
    cursor: 2,
    hasMore: true,
  });
  verify(await bob.call("sync", { after: firstSync.cursor }), "read", {
    messages: [message(3, 1, "Third")], cursor: 3, hasMore: false,
  });
  assert.equal((await bob.call("sync", { after: 4 })).status, "rejected");
  verify(await alice.call("read_status"), "read", reading(0, 2, 0));
  verify(await bob.call("read_status"), "read", reading(0, 1, 0));
  for (const through of [4, -1, 1.5, "2", Number.MAX_SAFE_INTEGER]) {
    assert.equal((await bob.call("mark_read", { through })).status, "rejected");
  }
  assert.equal((await bob.call("mark_read", { through: 2, source: subjects[0] })).status, "rejected");
  const marked = await bob.call("mark_read", { through: 2 });
  verify(marked, "committed", reading(2, 0, 0));
  for (const through of [2, 1, 0]) {
    const replay = await bob.call("mark_read", { through });
    verify(replay, "read", reading(2, 0, 0));
    assert.equal(replay.revision, marked.revision);
  }
  verify(await alice.call("read_status"), "read", reading(0, 2, aliceSequence));
  verify(await alice.call("mark_read", { through: 3 }), "committed", reading(3, 0, aliceSequence));
  verify(await bob.call("read_status"), "read", reading(2, 0, 3));
  verify(await bob.call("leave"), "committed", { status: "none" });
  assert.equal((await alice.call("history", { before: null })).status, "rejected");
  assert.equal((await alice.call("read_status")).status, "rejected");
  assert.equal((await bob.call("mark_read", { through: 3 })).status, "rejected");
  verify(await alice.call("invite"), "committed", { status: "outgoing" });
  verify(await bob.call("accept"), "committed", { status: "active" });
  await saveConversations(alice, bob);
  console.log("chat_tls_send_ok");
}

async function recover(alice, bob) {
  verify(await bob.call("group_status", { group: applicationGroup }), "read", {
    status: "member", name: renamedGroup, role: "member", members: [member(0, "owner"), member(1, "member")],
  });
  verify(await bob.call("history", { group: applicationGroup, before: null }), "read", {
    messages: [message(2, 1, "After approval"), message(3, 0, "Reply across the join boundary")], nextBefore: null,
  });
  verify(await alice.call("history", { group: applicationGroup, before: 2 }), "read", {
    messages: [message(1, 0, null)], nextBefore: null,
  });
  verify(await alice.call("sync", { group: applicationGroup, after: 3 }), "read", {
    messages: [], cursor: 3, hasMore: false, retracted: [1],
  });
  verify(await bob.call("sync", { group: applicationGroup, after: 3 }), "read", {
    messages: [], cursor: 3, hasMore: false,
  });
  verify(await alice.call("group_pending", { group: applicationGroup, after: 18 }), "read", {
    joinRequestsEnabled: true, entries: [{ peer: `user:${token(46)}`, invitation: 19, status: "invited" }], nextAfter: null,
  });

  verify(await alice.call("friend_status"), "read", { status: "friend", friendship: 4 });
  for (const client of [alice, bob]) {
    verify(await client.call("friend_request_count"), "read", { incoming: 0 });
  }
  verify(await bob.call("friend_list", { after: null }), "read", {
    entries: [
      ...Array.from({ length: 8 }, (_, index) => ({
        peer: `user:${token(index + 9)}`, status: "outgoing", invitation: 6 + 2 * index,
      })),
      { peer: user(0), status: "friend", friendship: 4 },
    ],
    nextAfter: null,
  });
  verify(await bob.call("group_status", { group }), "read", roster("owner", [member(0, "member"), member(1, "owner")]));
  verify(await bob.call("read_status", { group }), "read", { readThrough: 3, unreadCount: 0 });
  verify(await alice.call("history", { group, before: null }), "read", {
    messages: [message(2, 1, groupMessage), message(3, 0, "Welcome @" + user(1).slice(5))], nextBefore: 2,
  });
  verify(await bob.call("history", { group, before: null }), "read", { messages: [], nextBefore: null });
  verify(await alice.call("conversation_list", { after: null }), "read", {
    entries: [savedGroup, peerEntry(1, 4)], nextAfter: null,
  });
  verify(await bob.call("group_transfer", { group, peer: user(0), expectedRole: "member" }),
    "committed", roster("member", [member(0, "owner"), member(1, "member")]));
  verify(await bob.call("group_leave", { group }), "committed", { status: "left" });
  assert.equal((await bob.call("group_status", { group })).status, "rejected");
  assert.equal((await bob.call("conversation_preview", { group })).status, "rejected");
  assert.equal((await bob.call("conversation_preview", { group, metadataOnly: true })).status, "rejected");
  assert.equal((await bob.call("search", { group, query: "welcome", before: null })).status, "rejected");
  verify(await bob.call("conversation_list", { after: null }), "read", {
    entries: [{ ...savedGroup, pinned: false, muted: false }, peerEntry(0, 4)], nextAfter: null,
  });
  verify(await bob.call("conversation_remove", { group }), "committed", { status: "removed" });
  verify(await bob.call("conversation_remove", { group }), "read", { status: "removed" });
  verify(await alice.call("conversation_list", { after: null }), "read", {
    entries: [savedGroup, peerEntry(1, 4)], nextAfter: null,
  });
  console.log("chat_tls_saved_conversations_ok");
  verify(await alice.call("group_disband", { group }), "committed", { status: "disbanded" });
  assert.equal((await alice.call("group_create", { group, name: groupName })).status, "rejected");
  verify(await bob.call("sync", { after: 2 }), "read", {
    messages: [message(3, 1, "Third")], cursor: 3, hasMore: false,
  });
  verify(await bob.call("sync", { after: 3 }), "read", {
    messages: [], cursor: 3, hasMore: false,
  });
  verify(await alice.call("status"), "read", { status: "active" });
  const latest = await bob.call("history", { before: null });
  assert.equal(latest.status, "read");
  const page = JSON.parse(latest.value);
  assert.deepEqual(page.messages.at(-1), message(3, 1, "Third"));
  const older = await bob.call("history", { before: page.nextBefore });
  const all = [...JSON.parse(older.value).messages, ...page.messages];
  const original = all.find(entry => entry.text === marker);
  assert.ok(original);
  verify(await bob.call("search", { query: "测试消息", before: null, sender: user(0) }), "read", {
    messages: [original], nextBefore: null,
  });
  verify(await bob.call("search", { query: "测试消息", before: null, sender: user(1) }), "read", {
    messages: [], nextBefore: null,
  });
  verifySent(await alice.call("receipt", { token: token(1) }), "read", original.sequence, marker);
  verify(await alice.call("read_status"), "read", reading(3, 0, original.sequence));
  verify(await bob.call("read_status"), "read", reading(2, 0, 3));
  verifySent(await bob.call("send", { token: token(3), text: "After reading" }), "committed", 4);
  verify(await alice.call("read_status"), "read", reading(3, 1, original.sequence));
  verify(await bob.call("read_status"), "read", reading(2, 0, 3));
  const reply = { token: token(2), text: "Reply after reconnect", replyTo: 4, quote: { start: 6, end: 13 } };
  verifySent(await alice.call("send", reply), "committed", 5);
  verifySent(await alice.call("send", reply), "read", 5);
  verify(await alice.call("send", { ...reply, replyTo: 3 }), "read", { status: "token_conflict" });
  verify(await alice.call("send", { ...reply, quote: { start: 0, end: 5 } }), "read", { status: "token_conflict" });
  verify(await bob.call("sync", { after: 4 }), "read", {
    messages: [{ ...message(5, 0, reply.text), replyTo: 4, quote: "reading" }], cursor: 5, hasMore: false,
  });
  verifyMessageDetails(await bob.call("message_at", { sequence: 4 }), message(4, 1, "After reading"));
  verifyMessageDetails(await bob.call("message_at", { sequence: 5 }), {
    ...message(5, 0, reply.text), reference: { sequence: 4, sender: user(1), text: "reading" },
  });
  const windowState = { ...defaultAttachments, latestSequence: 5, readThrough: 2, unreadCount: 1 };
  verifyMessageDetails(await bob.call("conversation_window", { before: null }), {
    ...windowState, nextBefore: 4, nextAfter: null,
    messages: [message(4, 1, "After reading"), {
      ...message(5, 0, reply.text), reference: { sequence: 4, sender: user(1), text: "reading" },
    }],
  });
  verifyMessageDetails(await bob.call("conversation_window", { around: 4 }), {
    ...windowState, nextBefore: 3, nextAfter: 4,
    messages: [message(3, 1, "Third"), message(4, 1, "After reading")],
  });
  verifyMessageDetails(await bob.call("conversation_window", { after: 4 }), {
    ...windowState, nextBefore: 5, nextAfter: null,
    messages: [{ ...message(5, 0, reply.text), reference: {
      sequence: 4, sender: user(1), text: "reading",
    } }],
  });
  assert.equal((await bob.call("conversation_window", { before: null, after: 2 })).status, "rejected");
  assert.equal((await bob.call("message_at", { sequence: 6 })).status, "rejected");
  assert.equal((await bob.call("retract", { sequence: 5 })).status, "rejected");
  verify(await bob.call("retract", { sequence: 4 }), "committed", { status: "retracted", sequence: 4 });
  verifyMessageDetails(await alice.call("message_at", { sequence: 4 }), message(4, 1, null));
  verifyMessageDetails(await alice.call("message_at", { sequence: 5 }), {
    ...message(5, 0, reply.text), reference: { sequence: 4, sender: user(1) },
  });
  const window = await bob.call("conversation_window", { before: null });
  verifyMessageDetails(window, {
    ...windowState, nextBefore: 4, nextAfter: null,
    messages: [message(4, 1, null), {
      ...message(5, 0, reply.text), reference: { sequence: 4, sender: user(1) },
    }],
  });
  const items = JSON.parse(window.value).messages.map(entry => ({
    id: `m${entry.sequence}`,
    side: entry.sender === user(1) ? "outgoing" : "incoming",
    text: entry.text,
    ...(entry.reference && { quote: {
      id: `m${entry.reference.sequence}`, author: "Bob",
      ...(entry.reference.text !== undefined && { text: entry.reference.text }),
    } }),
  }));
  parseWidgetSnapshot(JSON.stringify({
    widgetVersion: 1, state: null,
    view: {
      layout: "conversation", text: "", actions: [], items,
      navigation: { id: "choose", label: "Chats", emptyText: "Empty", selected: "peer", items: [{ id: "peer", label: "Alice" }] },
    },
  }));
  verifyMessageDetails(await bob.call("conversation_window", { after: 4 }), {
    ...windowState, nextBefore: 5, nextAfter: null,
    messages: [{ ...message(5, 0, reply.text), reference: { sequence: 4, sender: user(1) } }],
  });
  verify(await bob.call("retract", { sequence: 4 }), "read", { status: "retracted", sequence: 4 });
  verify(await bob.call("receipt", { token: token(3) }), "read", { status: "retracted", sequence: 4 });
  verify(await bob.call("send", { token: token(3), text: "After reading" }), "read", { status: "retracted", sequence: 4 });
  verify(await alice.call("search", { query: "after", before: null }), "read", {
    messages: [{ ...message(5, 0, reply.text), replyTo: 4 }], nextBefore: null,
  });
  assert.equal((await alice.call("send", { ...reply, token: token(3) })).status, "rejected");
  verify(await alice.call("read_status"), "read", reading(3, 0, original.sequence));
  verify(await alice.call("sync", { after: 5 }), "read", {
    messages: [], cursor: 5, hasMore: false, retracted: [4],
  });
  verify(await alice.call("history", { before: null }), "read", {
    messages: [message(4, 1, null), { ...message(5, 0, reply.text), replyTo: 4 }], nextBefore: 4,
  });
  const preview = await bob.call("conversation_preview");
  verifyMessageDetails(preview, {
    readThrough: 2, unreadCount: 1, lastMessage: { ...message(5, 0, reply.text), replyTo: 4 },
  });
  verify(await bob.call("conversation_preview", { metadataOnly: true }), "read", {
    readThrough: 2, unreadCount: 1, lastMessageAt: JSON.parse(preview.value).lastMessage.sentAt,
  });
  for (const metadataOnly of [null, "true", 1]) {
    assert.equal((await bob.call("conversation_preview", { metadataOnly })).status, "rejected");
  }
  verify(await bob.call("read_status"), "read", reading(2, 1, 3));
  verifySent(await alice.call("send", { token: token(3), text: "Latest message" }), "committed", 6);
  const latestSummary = await bob.call("conversation_preview", { metadataOnly: true });
  const { lastMessageAt } = JSON.parse(latestSummary.value);
  assert(Number.isSafeInteger(lastMessageAt) && lastMessageAt > 0 && lastMessageAt <= Date.now());
  verify(latestSummary, "read", { readThrough: 2, unreadCount: 2, lastMessageAt });
  verify(await alice.call("retract", { sequence: 6 }), "committed", { status: "retracted", sequence: 6 });
  verify(await bob.call("conversation_preview", { metadataOnly: true }), "read", {
    readThrough: 2, unreadCount: 1, lastMessageAt,
  });
  verify(await bob.call("conversation_preview"), "read", {
    readThrough: 2, unreadCount: 1, lastMessage: { ...message(6, 0, null), sentAt: lastMessageAt },
  });
  verifySent(await bob.call("send", { token: token(4), text: "After withdrawal" }), "committed", 7);
  verifyMessageDetails(await alice.call("message_at", { sequence: 7 }), message(7, 1, "After withdrawal"));
  verify(await alice.call("friend_remove", { friendship: 4 }), "committed", { status: "none" });
  verify(await alice.call("conversation_list", { after: savedGroup.key }), "read", {
    entries: [peerEntry(1)], nextAfter: null,
  });
  verify(await bob.call("conversation_list", { after: null }), "read", { entries: [], nextAfter: null });
  verifyMessageDetails(await alice.call("message_at", { sequence: 7 }), message(7, 1, "After withdrawal"));
  const windowAfterRemoval = await alice.call("open");
  const readWindow = await alice.call("conversation_window", { before: null });
  assert.equal(windowAfterRemoval.status, "read");
  assert.equal(windowAfterRemoval.revision, readWindow.revision);
  assert.deepEqual(JSON.parse(windowAfterRemoval.value), JSON.parse(readWindow.value));
  verifyMessageDetails(windowAfterRemoval, {
    ...defaultAttachments,
    messages: [message(6, 0, null), message(7, 1, "After withdrawal")],
    nextBefore: 6, nextAfter: null, latestSequence: 7, readThrough: 3, unreadCount: 1,
  });
  console.log("chat_tls_friend_conversation_list_ok");
  console.log("chat_tls_open_window_ok");
  console.log("chat_tls_withdrawal_view_ok");
  console.log("chat_tls_message_search_ok");
  console.log("chat_tls_message_changes_ok");
  console.log("chat_tls_reopen_ok");
}

async function interactive(alice, bob) {
  const input = new ReadStream(openSync("/dev/tty", "r"));
  const lines = createInterface({ input, output: process.stdout, terminal: true });
  console.log("输入 A/B 加私聊操作，或加完整 JSON 对象访问好友、群聊。输入 quit 退出。");
  try {
    for (;;) {
      const line = (await lines.question("chat> ")).trim();
      if (line === "quit") break;
      const json = /^([AB])\s+(\{.*\})$/u.exec(line);
      if (json !== null) {
        let command;
        try {
          command = JSON.parse(json[2]);
          assert.equal(typeof command.operation, "string");
        } catch {
          console.error("请输入带 operation 的 JSON 对象。");
          continue;
        }
        const { operation, ...fields } = command;
        printResult(await (json[1] === "A" ? alice : bob).call(operation, fields));
        continue;
      }
      const [, name, operation, argument] = /^([AB])\s+(\w+)(?:\s+(.*))?$/u.exec(line) ?? [];
      if (!["status", "open", "invite", "accept", "decline", "cancel", "leave", "send", "history", "sync",
        "read_status", "mark_read", "retract", "message_at", "conversation_window", "search", "conversation_list", "conversation_preview"].includes(operation)) continue;
      const subject = name === "A" ? alice : bob;
      const fields = operation === "send" ? { token: randomBytes(16).toString("hex"), text: argument ?? "" }
        : operation === "history" || operation === "conversation_window" ? { before: argument ? Number(argument) : null }
        : operation === "search" ? { query: argument ?? "", before: null }
        : operation === "sync" ? { after: Number(argument ?? 0) }
        : operation === "mark_read" ? { through: argument === undefined ? null : Number(argument) }
        : (operation === "retract" || operation === "message_at") ? { sequence: Number(argument) }
        : operation === "conversation_list" ? { after: argument ?? null } : {};
      const result = await subject.call(operation, fields);
      printResult(result);
    }
  } finally {
    lines.close();
    input.destroy();
  }
}

function printResult(result) {
  console.log(JSON.stringify(result.value === undefined ? result : JSON.parse(result.value)));
}

async function ready(alice, bob) {
  for (const account of [alice, bob]) {
    verify(await account.call("status"), "read", { status: "none" });
    verify(await account.call("conversation_list", { after: null }), "read", { entries: [], nextAfter: null });
  }
  console.log("chat_fixture_two_subjects_ready");
}

async function preflight(alice, bob) {
  await ready(alice, bob);
  await send(alice, bob);
}

const run = { send, recover, interactive, ready, preflight }[process.argv[2]];
assert.equal(typeof run, "function");
const alice = await connect(0);
try {
  const bob = await connect(1);
  try { await run(alice, bob); } finally { bob.close(); }
} finally {
  alice.close();
}
