import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { SMALL_WIDGET_ATTACHMENT_BYTES, WIDGET_ATTACHMENT_PART_CHARS } from "@ekdys/plugin-sdk";
import { loadHandler } from "./bundle.mjs";

function checkDirectoryPages(handle, request, caller, groupId, group) {
  const idAt = i => i.toString(16).padStart(32, "0");
  // Input order must not determine which rows a page retains.
  const pairs = Array.from({length: 32}, (_, index) => {
    const invitation = (index * 19) % 32 + 1;
    const first = idAt(invitation);
    return {first, second: caller, invitation, requestedBy: invitation <= 16 ? null : first};
  });
  const friends = {latestInvitation: 32, pairs};
  const run = (fields, value, guard) => {
    const result = JSON.parse(handle({dataVersion: 1, request: request(fields),
      record: {value: JSON.stringify(value)},
      ...(guard === undefined ? {} : {guards: [{value: JSON.stringify(guard)}]}),
    }));
    assert.equal(result.value, null);
    assert(Buffer.byteLength(result.response) <= 2048);
    return JSON.parse(result.response);
  };
  function pages(fields, record, guard, limit, cursorOf) {
    let after = fields.after;
    const rows = [];
    do {
      const page = run({...fields, after}, record, guard);
      if (fields.requests) assert.equal(page.incoming, 16);
      assert(page.entries.length <= limit);
      rows.push(...page.entries);
      if (page.nextAfter !== null) {
        assert.equal(page.entries.length, limit);
        assert.equal(page.nextAfter, cursorOf(page.entries.at(-1)));
        assert(after === null || page.nextAfter > after);
      }
      after = page.nextAfter;
    } while (after !== null);
    return rows;
  }
  const list = {operation: "friend_list", after: null};
  const friendPages = (filter, size) => pages({...list, ...filter}, friends, undefined, size, row => row.peer);
  const ordered = Array.from({length:32}, (_, i) => "user:" + idAt(i + 1));
  assert.deepEqual(friendPages({},12).map(row => row.peer), ordered);
  assert.deepEqual(friendPages({query: "0"},5).map(row => row.peer), ordered);
  assert.deepEqual(friendPages({status: "incoming"},12).map(row => row.peer), ordered.slice(16));
  assert.deepEqual(friendPages({status: "outgoing"},12), []);

  const saved = [
    {key: "group:" + groupId, pinned: false, muted: true},
    {key: "peer:" + idAt(2), pinned: true, muted: false},
    {key: "peer:" + idAt(18), pinned: false, muted: true},
  ];
  const directory = {operation: "conversation_list", after: null, requests: true};
  const entries = pages(directory, saved, friends, 8, row => row.key);
  assert.deepEqual(entries.map(row => row.key), [
    saved[0].key, ...ordered.slice(0,16).map(user => "peer:" + user.slice(5)), saved.at(-1).key,
  ]);
  assert.deepEqual(entries[2], {...saved[1], peer: ordered[1], friendship: 2});
  assert.deepEqual(entries.at(-1), {...saved[2], peer: ordered[17]});
  assert.throws(() => run(directory, saved), /chat_request_invalid/);
  const search = {operation:"conversation_list", after:null, details:true, query:"room"};
  assert.deepEqual(JSON.parse(handle({dataVersion:1, request:request(search)})), {
    dataVersion:1, operation:"transform", record:"conversations:" + caller,
  });
  assert.deepEqual(run(search, saved.slice(1)), {entries:[], nextAfter:null});

  const pending = Array.from({length:15}, (_,i) => ({invitation:i+1, id:idAt(i+1)}));
  const roster = {...group, members: group.members.slice(0,1), latestInvitation: 15,
    invites: pending.filter(row => row.invitation % 2).reverse(),
    joinRequests: pending.filter(row => !(row.invitation % 2)).reverse()};
  const actions = pages({operation:"group_pending",group:groupId,after:0}, roster, undefined, 8,
    row => row.invitation);
  assert.deepEqual(actions, pending.map(({id,invitation}) => ({
    peer:"user:" + id, invitation, status: invitation % 2 ? "invited" : "requested",
  })));
}

export function checkServer(source, { defaultLocale, messages: tables }, manifest) {
  const expected = tag => Object.fromEntries(Array.from(tables.get(tag), ([key, message]) => [key, message.parts[0]]));
  const base = expected(defaultLocale);
  let now = 1_700_000_000_000;
  const handle = loadHandler(source, () => now);
  const initial = JSON.parse(handle({ eventVersion: 1, state: null, event: null }));
  assert.equal(initial.view.text, base.serviceTitle);
  assert.equal(initial.view.input.label, base.serviceInput);
  assert(typeof initial.view.text === "string" && typeof initial.view.input.label === "string");
  const cases = [...tables.keys()].map(tag => [tag, tag]);
  for (const [locale, resolved] of [...cases, ["zzz", defaultLocale], ["zh-Hans-CN", "zh"], ["es-419", defaultLocale]]) {
    const messages = expected(resolved);
    const output = JSON.parse(handle({
      dataVersion: 1,
      request: { action: "admin", source: "administrator", value: JSON.stringify({ operation: "describe", locale }) },
    }));
    assert.deepEqual(Object.keys(output).sort(), ["dataVersion", "description"]);
    assert.equal(output.dataVersion, 1);
    const view = output.description;
    const size = Buffer.byteLength(JSON.stringify(view));
    assert(size <= 2048, `management description ${locale} exceeds wire budget at ${size} bytes`);
    assert.deepEqual(view.sections.flatMap(({actions,rows}) => [...actions,...rows]).sort(),view.operations.map(op=>op.id).sort());
    assert.equal(view.title, messages.adminTitle);
    assert.deepEqual(view.operations.find(({id}) => id === "mute").toggleOff, {
      id: "unmute", label: messages.unmute, icon: "volumeOn",
    });
    assert.deepEqual(view.operations.find(({id}) => id === "group_list").search, {
      label: messages.searchGroups, keyPrefix: "group:",
    });
    assert(!view.operations.some(({id}) => id === "unmute" || id === "muted_list"));
    assert.deepEqual(view.operations.find(({id}) => id === "account_list").rowStatus, {
      read: "mute_states", label: messages.mutedAccount,
    });
    assert.equal(view.operations.find(({id}) => id === "retract_window").setting, "retractMinutes");
    assert(typeof view.title === "string" && view.title.length <= 80);
    for (const operation of view.operations) {
      assert.equal(operation.label, messages[operation.id]);
      assert(typeof operation.label === "string" && operation.label.length <= 80);
      if (operation.field !== undefined) {
        assert(typeof operation.field === "string" && operation.field.length <= 80);
      }
    }
  }

  const peer = `user:${"b".repeat(32)}`;
  function moderate(operation, value, record = null) {
    return JSON.parse(handle({
      dataVersion: 1,
      request: { action: "admin", source: "administrator", value: JSON.stringify({ operation, value }) },
      record: { value: record },
    }));
  }
  assert.deepEqual(JSON.parse(moderate("mute_states").response), { active: [] });
  assert.deepEqual(JSON.parse(moderate("attachment_rules", undefined).response), { formats: "png,txt,csv,json,m4a,mp4,jpeg", maxCount: 4 });
  const selectedFormats = moderate("set_formats", " TXT, PNG ");
  assert.deepEqual(JSON.parse(selectedFormats.response), { formats: "png,txt" });
  assert.deepEqual(JSON.parse(moderate("attachment_rules", undefined, selectedFormats.value).response), { formats: "png,txt", maxCount: 4 });
  assert.deepEqual(JSON.parse(moderate("set_formats", "none", selectedFormats.value).response), { formats: "none" });
  for (const formats of ["exe", "jpg", "png,png", "png,"]) assert.throws(() => moderate("set_formats", formats));

  assert.deepEqual(JSON.parse(moderate("set_formats", "pdf").response), { formats: "pdf" });
  assert.deepEqual(JSON.parse(moderate("set_formats", "jpeg").response), { formats: "jpeg" });

  assert.throws(() => moderate("set_max_bytes", "1024"));

  assert.deepEqual(JSON.parse(moderate("set_max_count", "2").response), { maxCount: 2 });
  for (const count of ["0", "5", "1.5", "01", ""]) assert.throws(() => moderate("set_max_count", count));

  const silenced = moderate("mute", peer);
  assert.deepEqual(JSON.parse(moderate("mute_states", undefined, silenced.value).response), { active: [peer] });
  const restored = moderate("unmute", peer, silenced.value);
  assert.deepEqual(JSON.parse(moderate("mute_states", undefined, restored.value).response), { active: [] });
  function groups(query, value) {
    return JSON.parse(handle({
      dataVersion: 1,
      request: { action: "admin", source: "administrator",
        value: JSON.stringify({ operation: "group_list", query, value }) },
    }));
  }
  const cursor = "group:" + "a".repeat(32);
  assert.deepEqual(groups("aa", cursor), {
    dataVersion: 1, operation: { keys: { prefix: "group:aa", after: cursor } },
  });
  assert.throws(() => groups("bb", cursor));
  assert.throws(() => groups("non-hex"));

  function message(operation, fields, record, guard = null) {
    const output = JSON.parse(handle({
      dataVersion: 1,
      request: { action: "chat", source: `subject:${"a".repeat(32)}`, value: JSON.stringify({ operation, peer, ...fields }) },
      record: { value: JSON.stringify(record) },
      guards: [{ value: guard === null ? null : JSON.stringify(guard) },
        ...(operation === "open" ? [{ value: null }] : [])],
    }));
    const value = JSON.parse(output.response);
    return { status: value.status, record: output.value, value, bytes: Buffer.byteLength(output.response) };
  }
  const fields = { token: "1".repeat(32), text: "Longer message" };
  for (const [source, terms, expected] of [
    ["xAAABAy", ["aa", "aba"], "x*****y"],
    ["xA\u200bBy", ["ab"], "x***y"],
    ["xA\u200bBy", ["a", "b"], "x*\u200b*y"],
    ["xＡﬃy", ["affi"], "x**y"],
    ["xA\u030ay", ["å"], "x**y"],
    ["xİ😀y", ["i\u0307😀"], "x**y"],
    ["前后前", ["前"], "*后*"],
  ]) {
    const result = message("send", { ...fields, text: source }, {
      relation: "active", read: { first: 0, second: 0 }, messages: [],
    }, { terms, muted: [] });
    assert.equal(result.value.text, expected);
  }
  const sent = message("send", fields, {
    relation: "active", read: { first: 0, second: 0 }, messages: [],
  });
  assert.deepEqual(sent.value, { status: "sent", sequence: 1, sentAt: now,
    accountNameRefs: ["user:" + "a".repeat(32)] });
  const conversation = JSON.parse(sent.record);
  assert.equal(message("message_at", { sequence: 1 }, conversation).value.sentAt, now);
  const attachmentConversation = { ...conversation, messages: [
    { ...conversation.messages[0], text: "Attachment",
      attachment: { slot: 1, bytes: 16, sha256: "a".repeat(64), name: "notes.txt" } },
  ] };
  const attachmentReply = { token: "2".repeat(32), text: "Reply to file", replyTo: 1 };
  const replyToFile = message("send", attachmentReply, attachmentConversation);
  assert.equal(replyToFile.status, "sent");
  const withReply = JSON.parse(replyToFile.record);
  assert.equal(message("conversation_window", { before: null }, withReply).value.messages[1].reference.text, "notes.txt");
  assert.throws(() => message("send", { ...attachmentReply, quote: { start: 0, end: 3 } }, attachmentConversation));
  const afterFileRetract = JSON.parse(message("retract", { sequence: 1 }, withReply).record);
  assert.equal(message("conversation_window", { before: null }, afterFileRetract).value.messages[1].reference.text, undefined);
  for (const [prefix, fits] of [["x".repeat(92), true], ["x".repeat(94), false]]) {
    const quoted = { ...conversation, messages: [
      { ...conversation.messages[0], text: prefix + "😀🙂" },
      { from: "second", token: "2".repeat(32), text: "Reply", replyTo: 1 },
    ] };
    const page = message("conversation_window", { before: null }, quoted).value;
    assert.equal(page.messages[1].reference.text, fits ? prefix + "😀" : prefix);
  }
  const summary = record => message("conversation_preview", { metadataOnly: true }, record);
  assert.deepEqual(summary(conversation).value, {
    readThrough: 0, unreadCount: 0, lastMessageAt: now,
  });
  assert.equal(summary(conversation).record, null);
  now += 299_999;
  assert.deepEqual(message("send", fields, conversation).value, sent.value);
  assert.deepEqual(message("receipt", { token: fields.token }, conversation).value, sent.value);
  const retracted = message("retract", { sequence: 1 }, conversation);
  assert.equal(retracted.status, "retracted");
  assert.deepEqual(summary(JSON.parse(retracted.record)).value, {
    readThrough: 0, unreadCount: 0, lastMessageAt: conversation.messages[0].sentAt,
  });
  now++;
  assert.equal(message("retract", { sequence: 1 }, conversation).status, "retract_expired");
  assert.equal(message("retract", { sequence: 1 }, conversation, { terms: [], muted: [], retractMinutes: 6 }).status, "retracted");
  assert.equal(message("retract", { sequence: 1 }, conversation, { terms: [], muted: [], retractMinutes: 0 }).status, "retract_expired");

  const body = "\\".repeat(576);
  const full = { relation: "active", read: { first: 0, second: 0 }, messages: [
    { from: "second", token: "2".repeat(32), text: body },
    { from: "second", token: "3".repeat(32), text: body, replyTo: 1, quote: { start: 0, end: 96 } },
    { from: "second", token: "4".repeat(32), text: body, replyTo: 1, quote: { start: 0, end: 96 } },
  ] };
  const caller = "a".repeat(32);
  const members = [caller, ...Array.from({length:15}, (_, i) => (i + 1).toString(16).padStart(32, "0"))];
  const group = { name: "\\".repeat(80), invites:[], latestInvitation:0,
    members: members.map((id, i) => ({id,role:i === 0 ? "owner" : "member",joinedThrough:0,readThrough:0})),
    messages: full.messages.map(message => ({...message,from:members[1],sentAt:now})) };
  const groupId = "2".repeat(32);
  const apiRequest = (operation, input, subject = caller) => ({
    dataVersion: 1,
    request: { action: "plugin-api", source: `subject:${subject}`,
      value: JSON.stringify({ api: "conversation", operation, input }) },
  });
  const groupOverview = (subject) => apiRequest("group-overview", { group: groupId }, subject);
  const unreadByKey = (key, subject) => apiRequest("unread-by-key", { key }, subject);
  const overview = groupOverview(caller);
  const groupKey = `group:${groupId}`;
  const selectedGroup = unreadByKey(groupKey);
  const peerKey = `peer:${peer.slice(5)}`;
  const direct = unreadByKey(peerKey);
  for (const [request, key] of [[overview, groupKey], [selectedGroup, groupKey], [direct, caller + peer.slice(5)]]) {
    assert.deepEqual(JSON.parse(handle(request)), {
      dataVersion: 1, operation: "transform", record: key,
    });
  }
  const readMetadata = (request, record) => {
    const result = JSON.parse(handle({ ...request, record: { value: record === null ? null : JSON.stringify(record) } }));
    assert.equal(result.value, null);
    return JSON.parse(result.response);
  };
  assert.deepEqual(readMetadata(overview, group), { name: group.name, role: "owner", count: "3" });
  assert.deepEqual(readMetadata(groupOverview(members[1]), group), { name: group.name, role: "member", count: "0" });
  assert.deepEqual(readMetadata(selectedGroup, group), { count: "3" });
  const exports = manifest.contributions.filter(item => item.type === "api.export");
  assert.deepEqual(exports.map(item => item.operation).sort(), ["group-overview", "unread-by-key"]);
  for (const [operation, inputs, projection] of [
    ["group-overview", [{ group: groupId }], readMetadata(overview, group)],
    ["unread-by-key", [{ key: groupKey }, { key: peerKey }], readMetadata(selectedGroup, group)],
  ]) {
    const api = exports.find(item => item.api === "conversation" && item.operation === operation);
    for (const input of inputs) {
      assert.deepEqual(Object.keys(input), api.input.map(field => field.name));
      for (const field of api.input) {
        assert(Buffer.byteLength(input[field.name]) <= field.maxBytes);
      }
    }
    assert.deepEqual(Object.keys(projection).sort(), api.output.map(field => field.name).sort());
    for (const field of api.output) {
      assert(Buffer.byteLength(projection[field.name]) <= field.maxBytes);
    }
  }
  const outsider = "b".repeat(32);
  for (const request of [overview, selectedGroup]) {
    for (const state of [null, "closed"]) {
      assert.throws(() => readMetadata(request, state), /chat_request_invalid/);
    }
  }
  for (const request of [groupOverview(outsider), unreadByKey(groupKey, outsider)]) {
    assert.throws(() => readMetadata(request, group), /chat_request_invalid/);
  }
  const recentlyJoined = { ...group, members: [
    { ...group.members[0], readThrough: 1, joinedThrough: 1 }, ...group.members.slice(1),
  ] };
  assert.deepEqual(readMetadata(selectedGroup, recentlyJoined), { count: "2" });
  assert.deepEqual(readMetadata(unreadByKey(groupKey, members[1]), group), { count: "0" });
  const fullGroup = { ...group, messages: Array.from({ length: 32 }, (_, index) => ({
    from: members[1], token: (index + 1).toString(16).padStart(32, "0"), text: "Synthetic message",
  })) };
  assert.deepEqual(readMetadata(selectedGroup, fullGroup), { count: "32" });
  fullGroup.messages[0].text = null;
  assert.deepEqual(readMetadata(selectedGroup, fullGroup), { count: "31" });

  assert.deepEqual(readMetadata(direct, full), { count: "3" });
  assert.deepEqual(readMetadata(unreadByKey(`peer:${caller}`, peer.slice(5)), full), { count: "0" });
  assert.deepEqual(readMetadata(direct, { ...full, read: { first: 2, second: 0 } }), { count: "1" });
  assert.throws(() => readMetadata(direct, null), /chat_request_invalid/);
  for (const relation of ["none", "first", "second"]) {
    assert.throws(() => readMetadata(direct, { ...full, relation }), /chat_request_invalid/);
  }
  for (const request of [
    unreadByKey(`peer:${caller}`),
    unreadByKey(peer),
    apiRequest("unread-by-key", { key: peerKey, subject: caller }),
    apiRequest("group-overview", { group: groupId, subject: caller }),
    apiRequest("summary", { group: groupId }),
    apiRequest("unread", { group: groupId }),
  ]) {
    assert.throws(() => handle(request), /chat_request_invalid/);
  }
  const groupReport = moderate("group_status", `group:${groupId}`, JSON.stringify(group));
  assert(Buffer.byteLength(groupReport.response) <= 2048, "full group report exceeds wire budget");
  assert.deepEqual(JSON.parse(groupReport.response), {
    status: "active", name: group.name,
    members: group.members.map(({ id, role }) => ({ id: `user:${id}`, role })),
  });
  const request = value => ({action:"chat",source:"subject:"+caller,value:JSON.stringify(value)});
  checkDirectoryPages(handle, request, caller, groupId, group);
  const groupWindow = JSON.parse(handle({ dataVersion:1,record:{value:JSON.stringify(group)},
    request:request({operation:"conversation_window",group:groupId,before:null}), guards: [{ value: null }] }));
  assert(Buffer.byteLength(groupWindow.response) <= 2048);
  const latestGroupWindow = JSON.parse(groupWindow.response);
  assert.deepEqual(latestGroupWindow.members, members.slice(1));
  assert.equal(latestGroupWindow.messages.at(-1).sequence, 3);
  assert.equal(latestGroupWindow.messages.at(-1).text, body);
  assert(latestGroupWindow.messages.at(-1).reference.text.length > 0);
  const entries = members.slice(1,9).map(id => ({key:"group:"+id,pinned:false,muted:false}));
  const directory = {dataVersion:1,request:request({operation:"conversation_list",after:null,details:true,requests:true})};
  const batch = JSON.parse(handle({...directory,record:{value:JSON.stringify(entries)},guards:[{value:null}]}));
  assert.deepEqual(batch.records, entries.map(entry => entry.key));
  function detail(values) {
    const projected = JSON.parse(handle({...directory,projection:{context:batch.context,values}}));
    assert.equal(projected.value, null);
    assert(Buffer.byteLength(projected.response) <= 2048);
    return JSON.parse(projected.response);
  }
  const page = detail(Array(8).fill(JSON.stringify(group)));
  assert.equal(page.entries[0].unreadCount,3);
  assert.equal(page.entries[0].lastMessageAt,now);
  assert.equal(page.entries[0].lastMessageSequence,3);
  assert(Buffer.byteLength(page.entries[0].lastMessagePreview) <= 75);
  assert(page.entries.length < entries.length);
  assert.equal(page.nextAfter,page.entries.at(-1).key);
  const otherGroup = {...group,members:group.members.filter(member => member.id !== caller)
    .map((member,i) => ({...member, role:i === 0 ? "owner" : "member"}))};
  const hidden = detail([JSON.stringify(otherGroup)]);
  assert.deepEqual(hidden.entries,[]);
  assert.equal(hidden.nextAfter,entries[0].key);
  const mixed = detail([null, '"closed"', JSON.stringify(otherGroup), JSON.stringify(group)]);
  assert.deepEqual(mixed.entries.map(entry => entry.key),[entries[3].key]);
  assert.equal(mixed.nextAfter,entries[3].key);
  assert.deepEqual(detail(Array(8).fill(null)),{entries:[],nextAfter:null,incoming:0});
  const search = { dataVersion: 1, request: request({
    operation: "conversation_list", after: null, details: true, query: group.name.slice(0, 2).toLowerCase(),
  }) };
  const searchBatch = JSON.parse(handle({
    ...search, record: {value: JSON.stringify(entries)},
  }));
  assert.equal(searchBatch.records.length, 5);
  const searchResult = JSON.parse(JSON.parse(handle({...search, projection: {
    context: searchBatch.context,
    values: [JSON.stringify(otherGroup), JSON.stringify(group)],
  }})).response);
  assert.deepEqual(searchResult.entries, [{key: entries[1].key, name: group.name}]);
  assert.equal(searchResult.nextAfter, entries[1].key);
  for (const [operation, fields] of [["open", {}], ["conversation_window", {before: null}]]) {
    const read = message(operation, {...fields, acknowledge:true}, full);
    assert.equal(read.value.unreadCount, 0);
    assert.equal(JSON.parse(read.record).read.first, 3);
    assert.equal(message(operation, {...fields, acknowledge:true}, JSON.parse(read.record)).record, null);
  }
  assert.throws(() => message("conversation_window", {before:2, acknowledge:true}, full));
  const opening = message("open", {}, full);
  assert.deepEqual(opening, message("conversation_window", { before: null }, full));
  for (const [input, sequence, previous, next] of [
    [{ before: null }, 3, 3, null],
    [{ around: 3 }, 3, 3, null],
    [{ after: 1 }, 2, 2, 2],
  ]) {
    const { value, bytes, record } = message("conversation_window", input, full);
    assert(bytes <= 2048);
    assert.equal(record, null);
    assert.deepEqual(value.messages, [{ sequence, sender: peer, text: body,
      reference: { sequence: 1, sender: peer, text: body.slice(0, 96) } }]);
    assert.equal(value.nextBefore, previous);
    assert.equal(value.nextAfter, next);
    assert.equal(value.latestSequence, 3);
    assert.equal(value.readThrough, 0);
    assert.equal(value.unreadCount, 3);
  }
  for (const operation of ["history", "search", "sync"]) {
    const forward = operation === "sync";
    let input = forward ? { after: 0 } : { before: null };
    if (operation === "search") input.query = "\\";
    for (const sequence of forward ? [1, 2, 3] : [3, 2, 1]) {
      const page = message(operation, input, full);
      assert(page.bytes <= 2048);
      assert.equal(page.record, null);
      assert.deepEqual(page.value.messages.map(item => [item.sequence, item.text]), [[sequence, body]]);
      if (forward) {
        assert.equal(page.value.cursor, sequence);
        assert.equal(page.value.hasMore, sequence !== 3);
        input = { after: page.value.cursor };
      } else {
        assert.equal(page.value.nextBefore, sequence === 1 ? null : sequence);
        input = { ...input, before: page.value.nextBefore };
      }
    }
  }
  const longSend = { ...fields, text: body, replyTo: 1, quote: { start: 0, end: 96 } };
  const sentLong = message("send", longSend, full);
  assert.equal(sentLong.status, "sent");
  assert.equal(JSON.parse(sentLong.record).messages.at(-1).text, body);
  assert.throws(() => message("send", { ...longSend, text: body + "a" }, full));
  const nearlyFull = { ...full, messages: Array.from({length: 24}, (_, i) => ({
    from: "second", token: (i + 2).toString(16).padStart(32, "0"), text: body,
  })) };
  const rejectedLong = message("send", longSend, nearlyFull);
  assert.equal(rejectedLong.status, "full");
  assert.equal(rejectedLong.record, null);

}

export function checkAccountDeletion(source) {
  const now = 1760000000000;
  const handle = loadHandler(source, () => now);
  const alice = "a".repeat(32);
  const bob = "b".repeat(32);
  const carol = "c".repeat(32);
  const group = "d".repeat(32);
  const erase = (id, value, batch) => JSON.parse(handle({
    accountDeletionVersion: 1, account: "user:" + alice,
    record: { id, value: JSON.stringify(value) },
    ...(batch ? { batch } : {}),
  }));
  const replace = (id, record) => {
    const decision = erase(id, record);
    assert.equal(decision.operation, "replace");
    const replacement = JSON.parse(decision.value);
    assert.deepEqual(erase(id, replacement), { operation: "keep" });
    return replacement;
  };
  const call = (action, fields, record) => JSON.parse(handle({
    dataVersion: 1, request: { action: "chat", source: "subject:" + bob, value: JSON.stringify({ operation: action, ...fields }) },
    record: { value: JSON.stringify(record) }, guards: [{ value: null }],
  }));

  const token = index => index.toString(16).padStart(32, "0");
  const file = { bytes: 3, sha256: "1".repeat(64), name: "example.txt" };
  const first = { from: alice, token: token(1), text: "Alice private body", sentAt: now };
  const response = { from: bob, token: token(2), text: "Bob keeps this", sentAt: now, replyTo: 1, quote: { start: 0, end: 5 } };
  const aliceFile = { from: alice, token: token(3), text: "Attachment", attachment: { ...file, slot: 1 } };
  const bobFile = { from: bob, token: token(4), text: "Attachment", attachment: { ...file, slot: 2 } };
  const aliceMember = { id: alice, role: "owner", joinedThrough: 0, readThrough: 4 };
  const bobMember = { id: bob, role: "member", joinedThrough: 0, readThrough: 1 };
  const state = { name: "Example", members: [aliceMember, bobMember], latestInvitation: 2,
    invites: [{ id: carol, invitation: 1 }], joinRequests: [], messages: [first, response, aliceFile, bobFile] };
  const groupKey = "group:" + group;
  assert.deepEqual(erase(groupKey, state), { operation: "blocked", reason: "group_owner" });
  aliceMember.role = "member";
  bobMember.role = "owner";
  const cleaned = replace(groupKey, state);
  const { quote, ...retainedReply } = response;
  assert.deepEqual(cleaned.messages, [
    { from: alice, text: null }, retainedReply, { from: alice, text: null, attachmentSlot: 1 }, bobFile,
  ]);
  assert.deepEqual(cleaned.members, [bobMember]);
  assert.deepEqual(cleaned.invites, state.invites);
  assert.equal(JSON.parse(call("attachment_slot", { group, count: 1 }, cleaned).response).slot, 3);
  assert.throws(() => call("attachment_read", { group, slot: 1, sequence: 3, part: 0 }, cleaned));
  assert.deepEqual(call("attachment_read", { group, slot: 2, sequence: 4, part: 0 }, cleaned).records,
    ["attachment:" + groupKey + ":2"]);
  const reply = JSON.parse(call("message_at", { group, sequence: 2 }, cleaned).response);
  assert.deepEqual(reply.reference, { sequence: 1, sender: "user:" + alice });
  assert.equal(reply.text, response.text);
  const waiting = { ...state, members: [bobMember], joinRequests: [{ id: alice, invitation: 2 }], messages: [] };
  waiting.members = [{ ...bobMember, readThrough: 0 }];
  assert.deepEqual(replace(groupKey, waiting).joinRequests, []);
  assert.deepEqual(erase(groupKey, "closed"), { operation: "keep" });

  const privateChat = replace(alice + bob, {
    relation: "active", read: { first: 2, second: 1 },
    messages: [{ ...first, from: "first" }, { ...response, from: "second" }],
  });
  assert.deepEqual(privateChat, {
    relation: "archived", read: { first: 0, second: 1 },
    messages: [{ from: "first", text: null }, { ...retainedReply, from: "second" }],
  });
  const peer = "user:" + alice;
  const history = JSON.parse(call("history", { peer, before: null }, privateChat).response);
  assert.deepEqual(history.messages.map(row => [row.sequence, row.text]), [[1, null], [2, response.text]]);
  assert.deepEqual(history.accountHistoryRefs, [peer, "user:" + bob]);
  assert.throws(() => call("send", { peer, token: token(5), text: "Cannot recreate" }, privateChat));
  assert.throws(() => call("invite", { peer }, privateChat));
  const previouslyClosed = replace(alice + bob, { ...privateChat, relation: "none" });
  assert.equal(previouslyClosed.relation, "closed");
  assert.throws(() => call("history", { peer, before: null }, previouslyClosed));
  assert.throws(() => call("invite", { peer }, previouslyClosed));
  assert.deepEqual(erase(bob + carol, privateChat), { operation: "keep" });
  assert.deepEqual(erase("conversations:" + alice, [{ key: "peer:" + bob, pinned: false, muted: true }]), { operation: "delete" });
  assert.deepEqual(erase("conversations:" + bob, [{ key: "peer:" + alice, pinned: true, muted: false }]), { operation: "keep" });
  const otherFriendship = { first: bob, second: carol, invitation: 2, requestedBy: bob };
  assert.deepEqual(replace("friends", { latestInvitation: 2, pairs: [
    { first: alice, second: bob, invitation: 1, requestedBy: null }, otherFriendship,
  ] }), { latestInvitation: 2, pairs: [otherFriendship] });
  const moderation = replace("moderation", { terms: ["spam"], muted: [alice, bob] });
  assert.deepEqual(moderation.muted, [bob]);
  assert.deepEqual(moderation.terms, ["spam"]);

  const small = { ...file, parts: ["YWJj"], sender: alice, token: token(5), startedAt: now };
  const eraseSmall = value => erase("attachment:" + groupKey + ":1", value);
  assert.deepEqual(eraseSmall({ cancelled: true }), { operation: "keep" });
  assert.deepEqual(eraseSmall(small), { operation: "delete" });
  for (const invalid of [
    { parts: undefined }, { parts: [] }, { parts: "YWJj" }, { name: "../file.txt" },
    { sha256: "z".repeat(64) }, { extra: true },
  ]) assert.throws(() => eraseSmall({ ...small, ...invalid }), /chat_request_invalid/u);
  assert.throws(() => eraseSmall({ ...small, parts: ["YWJj", "YWJj"] }), /invalid_attachment_page/u);
  const firstPart = "A".repeat(WIDGET_ATTACHMENT_PART_CHARS);
  const partial = { ...file, bytes: WIDGET_ATTACHMENT_PART_CHARS / 4 * 3 + 1, parts: [firstPart] };
  const withLast = last => ({ ...small, batch: { count: 2, files: [last] } });
  assert.deepEqual(eraseSmall(withLast(partial)), { operation: "delete" });
  assert.deepEqual(eraseSmall(withLast({ ...partial, parts: [firstPart, "AQ=="] })), { operation: "delete" });
  assert.throws(() => eraseSmall(withLast({ ...partial, parts: [firstPart, "AB=="] })), /invalid_attachment_page/u);
  assert.throws(() => eraseSmall(withLast({ ...partial, bytes: SMALL_WIDGET_ATTACHMENT_BYTES + 1 })), /chat_request_invalid/u);
  assert.throws(() => eraseSmall({ ...withLast(partial), ...partial }), /chat_request_invalid/u);
  assert.deepEqual(erase("attachment:" + groupKey + ":2", { ...small, sender: bob }), { operation: "keep" });
  const pairKey = BigInt("0x" + alice + bob).toString(36);
  assert.deepEqual(erase("attachment:" + pairKey + ":1", small), { operation: "delete" });
  assert.throws(() => erase("attachment:" + pairKey + ":1", { ...small, sender: carol }));
  const batchKey = "batch:" + groupKey + ":3";
  const batch = { sender: alice, token: token(6), generation: 7, startedAt: now, files: [file] };
  const retired = replace(batchKey, batch);
  assert.deepEqual(retired, { generation: 7 });
  const parent = { id: batchKey, value: JSON.stringify(batch) };
  const privateParent = { ...parent, id: "batch:" + pairKey + ":32" };
  const packed = "p:" + pairKey + ":" + (31 * 4).toString(36) + ":" + (1000000).toString(36);
  const fragment = { generation: 7, owner: alice, parts: ["YWJj"] };
  assert.deepEqual(erase(packed, fragment, privateParent), { operation: "delete" });
  assert.deepEqual(erase(packed, { ...fragment, generation: 6, owner: bob }, privateParent), { operation: "keep" });
  assert.throws(() => erase(packed, fragment, parent));
  assert.throws(() => erase(packed, { ...fragment, owner: carol }, privateParent));
  assert.throws(() => erase(packed.replace(/:([^:]+)$/u, ":0$1"), fragment, privateParent));
  assert.deepEqual(erase(batchKey + ":0:0", { generation: 7, owner: alice, parts: ["YWJj"] }, parent), { operation: "delete" });
  assert.deepEqual(erase(batchKey + ":0:1", { generation: 6, owner: bob, parts: ["YWJj"] }, parent), { operation: "keep" });
  assert.throws(() => erase(batchKey + ":0:0", { generation: 7, parts: ["YWJj"] }, parent));
  assert.throws(() => erase(batchKey + ":0:0", { generation: 7, owner: bob, parts: ["YWJj"] }, parent));
  assert.throws(() => erase(batchKey + ":0:0", { generation: 8, owner: alice, parts: ["YWJj"] }, parent));
  assert.throws(() => erase(batchKey + ":0:0", { generation: 7, owner: alice, parts: ["YWJj"] }));
  assert.throws(() => erase("unknown", {}));
  const prepared = JSON.parse(handle({
    dataVersion: 1, request: { action: "chat", source: "subject:" + bob, value: JSON.stringify({
      operation: "attachment_prepare", group, slot: 3, token: token(7), files: [file],
    }) },
    record: { value: JSON.stringify(retired) },
    guards: [{ value: JSON.stringify(cleaned) }, { value: null }, { value: null }],
  }));
  assert.equal(JSON.parse(prepared.value).generation, 8);
  assert.throws(() => call("account_deletion", { account: "user:" + alice }, cleaned));
}

export function checkAttachmentDelivery(source, bytes, jpeg, clips) {
  let now = 1760000000000;
  const handle = loadHandler(source, () => now);
  const a = "a".repeat(32);
  const b = "b".repeat(32);
  const c = "c".repeat(32);
  const group = "d".repeat(32);
  const groupKey = "group:" + group;
  const token = "1".repeat(32);
  const records = new Map([[groupKey, JSON.stringify({
    name: "Test", members: [
      { id: a, role: "owner", joinedThrough: 0, readThrough: 0 },
      { id: b, role: "member", joinedThrough: 0, readThrough: 0 },
    ], invites: [], latestInvitation: 0, messages: [],
  })]]);
  const encoded = bytes.toString("base64");
  const sha256 = createHash("sha256").update(bytes).digest("hex");
  const parts = encoded.match(/.{1,1536}/gu);
  assert(parts.length > 1);
  const worstPeer = "e".repeat(32);
  const worstCaller = "f".repeat(32);
  const privateRead = { dataVersion: 1, request: {
    action: "chat", source: "subject:" + worstCaller,
    value: JSON.stringify({ operation: "attachment_read", peer: "user:" + worstPeer, sequence: 32, slot: 32, part: 0 }),
  } };
  const privatePlan = JSON.parse(handle(privateRead));
  assert.equal(privatePlan.record, worstPeer + worstCaller);
  const privateSelection = JSON.parse(handle({ ...privateRead, record: { value: JSON.stringify({
    relation: "active", read: { first: 0, second: 0 },
    messages: Array.from({ length: 32 }, (_, index) => ({
      from: "first", token: index.toString(16).padStart(32, "0"), text: "Attachment",
      attachment: { slot: index + 1, bytes: bytes.length, sha256 },
    })),
  }) } }));
  assert(Buffer.byteLength(privateSelection.records[0]) <= 64, "private attachment record exceeds key budget");
  const lastPart = Math.ceil(Number.MAX_SAFE_INTEGER / 1152) - 1;
  const pageKey = (slot, index, part) => JSON.parse(handle({ dataVersion: 1, request: {
    action: "chat", source: "subject:" + worstCaller,
    value: JSON.stringify({ operation: "attachment_write_part", peer: "user:" + worstPeer,
      slot, index, token, part, data: "YQ==" }),
  } })).record;
  const keys = [pageKey(32, 0, lastPart), pageKey(31, 1, lastPart), pageKey(32, 0, lastPart - 4)];
  assert(keys.every(key => key.length <= 64));
  assert.equal(new Set(keys).size, keys.length);

  let fileTransferLimit;
  const call = (caller, operation, fields = {}) => {
    if (["attachment_slot", "attachment_append", "attachment_send"].includes(operation)) {
      fields = { count: 1, ...(operation === "attachment_append" ? { index: 0 } : {}), ...fields };
    }
    const input = {
      dataVersion: 1,
      request: { action: "chat", source: "subject:" + caller, value: JSON.stringify({ operation, group, ...fields }) },
    };
    const plan = JSON.parse(handle(input));
    assert.equal(plan.operation, "transform");
    const record = key => ({ value: records.get(key) ?? null });
    const data = JSON.stringify({ ...input, record: { ...record(plan.record), ...(plan.fileTransferPolicy && { fileTransferLimit }) },
      ...(plan.guards ? { guards: plan.guards.map(record) } : {}) });
    assert(Buffer.byteLength(data) <= 65536);
    let result = JSON.parse(handle(JSON.parse(data)));
    if (result.records) {
      const projected = { ...input, projection: {
        context: result.context, values: result.records.map(key => record(key).value),
      } };
      assert(Buffer.byteLength(JSON.stringify(projected)) <= 65536);
      result = JSON.parse(handle(projected));
      assert.equal(result.value, null, "projected attachment reads are read-only");
    }
    if (result.value !== null) records.set(plan.record, result.value);
    return JSON.parse(result.response);
  };
  const imageName = "原图.PNG";
  const upload = (sender, slot, id, part, data = parts[part]) => call(sender, "attachment_append",
    { slot, token: id, part, data, bytes: bytes.length, sha256, name: imageName });
  const read = (sender, part) => call(sender, "attachment_read", { slot: 1, sequence: 1, part });
  assert.equal(call(a, "attachment_slot").slot, 1);
  assert.throws(() => upload(a, 1, token, 1));
  assert.throws(() => upload(c, 1, token, 0));
  assert.throws(() => upload(a, 1, token, 0, "A".repeat(1536)));
  records.set("moderation", JSON.stringify({ terms: [], muted: [], formats: ["txt"] }));
  assert.equal(upload(a, 1, token, 0).status, "format_disabled");
  records.delete("moderation");
  assert.equal(upload(a, 1, token, 0).status, "staged");
  assert.equal(upload(a, 1, token, 0).status, "staged");
  assert.equal(upload(b, 1, "2".repeat(32), 0).status, "busy");
  assert.equal(upload(a, 1, "2".repeat(32), 0).status, "busy");
  assert.equal(call(a, "attachment_cancel", { slot: 1, token: "2".repeat(32) }).status, "cancelled");
  assert.equal(upload(a, 1, token, 0).status, "staged");
  assert.throws(() => read(b, 0));
  assert.throws(() => call(a, "attachment_send", { slot: 1, token }));
  for (let part = 1; part < parts.length; part++) upload(a, 1, token, part);
  records.set("moderation", JSON.stringify({ terms: [], muted: [a], retractMinutes: 5 }));
  assert.equal(call(a, "attachment_send", { slot: 1, token }).status, "muted");
  records.delete("moderation");
  const sent = call(a, "attachment_send", { slot: 1, token });
  assert.deepEqual(sent.receipts[0].attachment, { slot: 1, bytes: bytes.length, sha256, name: imageName });
  assert.deepEqual(call(a, "attachment_send", { slot: 1, token }), sent);
  assert.throws(() => upload(a, 1, token, 0));
  assert.equal(call(a, "attachment_slot").slot, 2);
  assert.throws(() => read(c, 0));
  assert.equal(parts.map((_, part) => read(b, part).data).join(""), encoded);

  const groupState = JSON.parse(records.get(groupKey));
  groupState.members.push({ id: c, role: "member", joinedThrough: 1, readThrough: 1 });
  records.set(groupKey, JSON.stringify(groupState));
  assert.throws(() => read(c, 0));
  assert.equal(call(a, "retract", { sequence: 1 }).status, "retracted");
  assert.throws(() => read(b, 0));
  assert.equal(call(a, "attachment_slot").slot, 2);
  const nextToken = "3".repeat(32);
  upload(a, 2, nextToken, 0);
  assert.equal(call(a, "attachment_cancel", { slot: 2, token: nextToken }).status, "cancelled");
  assert.throws(() => upload(a, 2, nextToken, 1));
  upload(a, 2, nextToken, 0);
  now += 30_000;
  assert.throws(() => upload(a, 2, nextToken, 1));
  assert.equal(upload(b, 2, "4".repeat(32), 0).status, "staged");
  assert.equal(call(b, "attachment_cancel", { slot: 2, token: "4".repeat(32) }).status, "cancelled");

  const file = Buffer.from('{"name":"中文","ok":true}\n');
  const fileToken = "5".repeat(32);
  const fields = { slot: 2, token: fileToken, part: 0, data: file.toString("base64"), bytes: file.length,
    sha256: createHash("sha256").update(file).digest("hex"), name: "brief.json" };
  // Declared bytes and every decoded part must agree before staging.
  assert.throws(() => call(b, "attachment_append", { ...fields, bytes: fields.bytes - 1 }));
  assert.throws(() => call(b, "attachment_append", { ...fields, name: "../brief.json" }));
  assert.throws(() => call(b, "attachment_append", { ...fields, name: "brief.exe" }));
  assert.throws(() => call(b, "attachment_append", { ...fields, sha256: "z".repeat(64) }));
  assert.throws(() => call(b, "attachment_append", { ...fields, extra: true }));
  assert.throws(() => call(b, "attachment_append", {
    ...fields, bytes: SMALL_WIDGET_ATTACHMENT_BYTES + 1, data: "A".repeat(WIDGET_ATTACHMENT_PART_CHARS),
  }));
  assert.equal(call(b, "attachment_append", fields).status, "staged");
  records.set("moderation", JSON.stringify({ terms: [], muted: [], formats: ["png"] }));
  assert.equal(call(b, "attachment_send", { slot: 2, token: fileToken }).status, "format_disabled");
  records.set("moderation", JSON.stringify({ terms: [], muted: [], formats: ["json"] }));
  fileTransferLimit = String(file.length - 1);
  assert.equal(call(b, "attachment_append", fields).status, "attachment_too_large");
  assert.equal(call(b, "attachment_send", { slot: 2, token: fileToken }).status, "attachment_too_large");
  fileTransferLimit = String(file.length);
  const fileSent = call(b, "attachment_send", { slot: 2, token: fileToken });
  fileTransferLimit = undefined;
  assert.equal(fileSent.receipts[0].attachment.name, "brief.json");
  fileTransferLimit = String(file.length - 1);
  assert.deepEqual(call(a, "attachment_read", { slot: 2, sequence: 2, part: 0 }), { status: "attachment_too_large" });
  fileTransferLimit = String(file.length);
  assert.equal(call(a, "attachment_read", { slot: 2, sequence: 2, part: 0 }).data, fields.data);
  fileTransferLimit = undefined;
  records.set("moderation", JSON.stringify({ terms: [], muted: [], formats: [] }));
  assert.equal(call(a, "attachment_read", { slot: 2, sequence: 2, part: 0 }).data, fields.data);
  assert.deepEqual(call(b, "attachment_send", { slot: 2, token: fileToken }), fileSent);
  assert.equal(call(b, "conversation_window", { before: null }).formatMask, 0);
  records.delete("moderation");
  assert.equal(call(a, "attachment_append", { ...fields, slot: 3, data: Buffer.alloc(file.length, 0x41).toString("base64") }).status, "staged");
  assert.throws(() => call(a, "attachment_send", { slot: 3, token: fileToken }));
  assert.equal(call(a, "attachment_cancel", { slot: 3, token: fileToken }).status, "cancelled");

  const pdf = Buffer.from("%PDF-1.7\n%%EOF\n");
  const pdfPart = { ...fields, slot: 3, token: "6".repeat(32), name: "brief.pdf",
    bytes: pdf.length, data: pdf.toString("base64"), sha256: createHash("sha256").update(pdf).digest("hex") };
  assert.equal(call(a, "attachment_append", pdfPart).status, "format_disabled");
  records.set("moderation", JSON.stringify({ terms: [], muted: [], formats: ["pdf"] }));
  assert.equal(call(a, "attachment_append", { ...pdfPart, data: Buffer.alloc(pdf.length).toString("base64") }).status, "staged");
  assert.throws(() => call(a, "attachment_send", { slot: 3, token: pdfPart.token }));
  assert.equal(call(a, "attachment_cancel", { slot: 3, token: pdfPart.token }).status, "cancelled");
  assert.equal(call(a, "attachment_append", pdfPart).status, "staged");
  const pdfSent = call(a, "attachment_send", { slot: 3, token: pdfPart.token });
  assert.equal(pdfSent.receipts[0].attachment.name, pdfPart.name);
  assert.equal(call(b, "attachment_read", { slot: 3, sequence: 3, part: 0 }).data, pdfPart.data);
  records.delete("moderation");

  const batchToken = "7".repeat(32);
  const batch = { slot: 4, token: batchToken, count: 2 };
  assert.equal(call(a, "attachment_slot", { count: 2 }).slot, 4);
  assert.throws(() => call(a, "attachment_append", { ...fields, ...batch, index: 1 }));
  assert.equal(call(a, "attachment_append", { ...fields, ...batch, index: 0 }).status, "staged");
  assert.throws(() => call(a, "attachment_send", batch));
  assert.equal(call(a, "attachment_append", { ...fields, ...batch, index: 1, name: "second.json" }).status, "staged");
  records.set("moderation", JSON.stringify({ terms: [], muted: [], maxCount: 1 }));
  assert.equal(call(a, "attachment_slot", { count: 2 }).status, "attachment_count_exceeded");
  assert.equal(call(a, "attachment_send", batch).status, "attachment_count_exceeded");
  assert.throws(() => call(b, "attachment_read", { slot: 4, sequence: 4, part: 0 }));
  records.delete("moderation");
  const delivered = call(a, "attachment_send", batch);
  assert.deepEqual(delivered.receipts.map(row => row.attachment.name), ["brief.json", "second.json"]);
  assert.deepEqual(call(a, "attachment_send", batch), delivered);
  assert.equal(call(b, "attachment_read", { slot: 4, sequence: 5, part: 0 }).data, fields.data);

  const photo = { slot: 6, token: "a".repeat(32), part: 0, name: "相片.JPG",
    data: jpeg.toString("base64"), bytes: jpeg.length, sha256: createHash("sha256").update(jpeg).digest("hex") };
  records.set("moderation", JSON.stringify({ terms: [], muted: [], formats: ["png"] }));
  assert.equal(call(a, "attachment_append", photo).status, "format_disabled");
  records.set("moderation", JSON.stringify({ terms: [], muted: [], formats: ["jpeg"] }));
  assert.throws(() => call(a, "attachment_append", {
    ...photo, data: Buffer.alloc(jpeg.length).toString("base64"),
  }));
  assert.equal(call(a, "attachment_append", photo).status, "staged");
  const photoSent = call(a, "attachment_send", { slot: photo.slot, token: photo.token });
  const { attachment: photoRef, sequence: photoSequence } = photoSent.receipts[0];
  assert.equal(photoRef.name, photo.name);
  assert.equal(call(b, "attachment_read", { slot: photo.slot, sequence: photoSequence, part: 0 }).data, photo.data);
  records.delete("moderation");

  groupState.members = [{ id: a, role: "owner", joinedThrough: 0, readThrough: 0 },
    ...Array.from({ length: 15 }, (_, i) => ({
      id: (i + 1).toString(16).padStart(32, "0"), role: "admin", joinedThrough: 0, readThrough: 0,
    }))];
  groupState.name = "x" + "\\".repeat(79);
  groupState.joinRequests = Array.from({ length: 8 }, (_, i) => ({
    id: (i + 100).toString(16).padStart(32, "0"), invitation: i + 1,
  }));
  groupState.latestInvitation = 8;
  groupState.messages = [];
  records.set(groupKey, JSON.stringify(groupState));
  const largest = Buffer.alloc(4608);
  bytes.copy(largest);
  const chunks = largest.toString("base64").match(/.{1,1536}/gu);
  const largestDigest = createHash("sha256").update(largest).digest("hex");
  // Stage a maximum-size batch first. The same objects must remain readable
  // after enough escaped text is added to exceed a combined worker input.
  const attachmentKey = "attachment:" + groupKey + ":1";
  records.delete(attachmentKey);
  const largeBatch = { slot: 1, token, count: 4 };
  for (let index = 0; index < largeBatch.count; index++) {
    for (const [part, data] of chunks.entries()) {
      assert.equal(call(a, "attachment_append", { ...largeBatch, index, part,
        bytes: largest.length, data, sha256: largestDigest,
        ...(index === 0 ? { name: "original.png" } : {}) }).status, "staged");
    }
  }
  const largestReceipts = call(a, "attachment_send", largeBatch).receipts;
  assert.equal(largestReceipts.length, 4);
  assert.equal(largestReceipts[0].attachment.name, "original.png");
  for (let index = 4; index < 32; index++) {
    const status = call(a, "send", { token: (index + 100).toString(16).padStart(32, "0"), text: "\\".repeat(576) }).status;
    if (status === "full") break;
    assert.equal(status, "sent");
  }
  assert(Buffer.byteLength(JSON.stringify([records.get(groupKey), records.get(attachmentKey)])) > 65536);
  for (const [part, data] of chunks.entries()) {
    assert.equal(call(a, "attachment_read", { slot: 1, sequence: 4, part }).data, data);
  }
  assert.equal(call(a, "attachment_read", { slot: 1, sequence: 4, part: 0, page: true }).data, largest.toString("base64"));

  // Verify a single item at the previous large-history boundary as well.
  groupState.messages = JSON.parse(records.get(groupKey)).messages.slice(4);
  records.set(groupKey, JSON.stringify(groupState));
  records.delete(attachmentKey);
  for (const [part, data] of chunks.entries()) {
    assert.equal(call(a, "attachment_append", { slot: 1, token, part,
      bytes: largest.length, data, sha256: largestDigest }).status, "staged");
  }
  assert.equal(call(a, "attachment_cancel", { slot: 1, token }).status, "cancelled");
  groupState.messages = [];
  groupState.members = [
    { id: a, role: "owner", joinedThrough: 0, readThrough: 0 },
    { id: b, role: "member", joinedThrough: 0, readThrough: 0 },
  ];
  records.set(groupKey, JSON.stringify(groupState));
  const pagedFiles = [...clips, { name: "photo.jpeg", content: jpeg }];
  const media = pagedFiles.map(({ name, content }) => ({
    name, bytes: content.length, sha256: createHash("sha256").update(content).digest("hex"),
  }));
  const segments = pagedFiles.map(({ content }) => content.toString("base64").match(/.{1,1536}/gu));
  const uploadCommand = { slot: 1, token: "8".repeat(32) };
  const prepare = (caller = a, command = uploadCommand, layout = {}) =>
    call(caller, "attachment_prepare", { ...command, ...layout, files: media });
  const write = (index, part, caller = a, command = uploadCommand) =>
    call(caller, "attachment_write_part", {
      ...command, index, part, data: segments[index][part],
      ...(index !== 0 && part === 0 ? { previous: segments[index - 1].length - 1 } : {}),
    });
  const writePage = (index, part, data = segments[index].slice(part, part + 8).join("")) =>
    call(a, "attachment_write_part", { ...uploadCommand, index, part, data, page: true,
      ...(index !== 0 && part === 0 ? { previous: segments[index - 1].length - 1 } : {}) });
  const publish = () => call(a, "attachment_publish",
    { ...uploadCommand, pageParts: 8, index: segments.length - 1, part: segments.at(-1).length - 1 });
  const largestFile = Math.max(...media.map(file => file.bytes));
  fileTransferLimit = String(largestFile - 1);
  assert.equal(prepare().status, "attachment_too_large");
  fileTransferLimit = String(largestFile);
  assert.equal(prepare().status, "prepared");
  assert.equal(prepare(a, { ...uploadCommand, token: "9".repeat(32) }).status, "busy");
  assert.equal(upload(b, 1, token, 0).status, "busy");
  assert.throws(() => write(0, 4));
  assert.throws(() => write(1, 0));
  assert.throws(publish);
  const firstClip = Buffer.from(segments[0][0], "base64");
  for (const length of [12, 17, firstClip.length + 4, 0xfffffffc]) {
    firstClip.writeUInt32BE(length);
    assert.throws(() => call(a, "attachment_write_part", {
      ...uploadCommand, index: 0, part: 0, data: firstClip.toString("base64"),
    }));
  }
  assert.equal(write(0, 0).status, "staged");
  const firstPage = `batch:${groupKey}:1:0:0`;
  const page = JSON.parse(records.get(firstPage));
  assert.equal(page.owner, a);
  records.set(firstPage, JSON.stringify({ ...page, owner: b }));
  assert.throws(() => write(0, 1));
  const { owner: _owner, ...beforeOwnershipTracking } = page;
  records.set(firstPage, JSON.stringify(beforeOwnershipTracking));
  assert.throws(() => write(0, 0));
  assert.equal(records.get(firstPage), JSON.stringify(beforeOwnershipTracking));
  records.set(firstPage, JSON.stringify({ ...page, generation: page.generation + 1 }));
  assert.throws(() => write(0, 0));
  records.set(firstPage, JSON.stringify(page));
  fileTransferLimit = "1";
  assert.equal(write(0, 1).status, "attachment_too_large");
  assert.throws(() => writePage(0, 0));
  assert.throws(() => call(b, "attachment_read", { slot: 1, sequence: 1, part: 0 }));
  fileTransferLimit = undefined;
  assert.equal(call(a, "attachment_abort", { ...uploadCommand, token: token }).status, "cancelled");
  assert.throws(() => write(0, 1, b));
  assert.equal(call(a, "attachment_abort", uploadCommand).status, "cancelled");
  assert.equal(prepare(a, uploadCommand, { pageParts: 8 }).status, "prepared");
  fileTransferLimit = "1";
  assert.equal(writePage(0, 0).status, "attachment_too_large");
  fileTransferLimit = undefined;
  assert.throws(() => write(0, 1), "stale parts from the old attempt must not be used");
  for (const [index, parts] of segments.entries()) {
    assert.throws(() => writePage(index, 1));
    assert.throws(() => writePage(index, 0, parts[0] + "="));
    for (let part = 0; part < parts.length; part += 8) {
      assert.equal(writePage(index, part).status, "staged");
      assert.equal(writePage(index, part).status, "staged");
    }
  }
  assert.throws(() => call(b, "attachment_read", { slot: 1, sequence: 1, part: 0 }));
  records.set("moderation", JSON.stringify({ terms: [], muted: [], formats: ["m4a"] }));
  assert.equal(publish().status, "format_disabled");
  records.delete("moderation");
  fileTransferLimit = String(largestFile - 1);
  assert.equal(publish().status, "attachment_too_large");
  fileTransferLimit = String(largestFile);
  const committed = publish();
  assert.equal(committed.status, "sent");
  assert.deepEqual(committed.receipts.map(row => row.attachment.name), media.map(file => file.name));
  assert.deepEqual(publish(), committed);
  for (const [index, parts] of segments.entries()) {
    const received = parts.map((_, part) =>
      call(b, "attachment_read", { slot: 1, sequence: index + 1, part }).data);
    assert.deepEqual(received, parts);
    for (let part = 0; part < parts.length; part += 8) {
      const page = call(b, "attachment_read", { slot: 1, sequence: index + 1, part, page: true });
      assert.equal(page.data, parts.slice(part, part + 8).join(""));
    }
  }
  assert.equal(call(a, "retract", { sequence: 2 }).status, "retracted");
  assert.throws(() => call(b, "attachment_read", { slot: 1, sequence: 2, part: 8 }));

  const next = { slot: media.length + 1, token: "9".repeat(32) };
  const layout = { ...next, pageParts: 8 };
  const pageBytes = 8 * 1152;
  const content = Buffer.alloc(1000 * 1152 + 1, 65);
  for (let boundary = pageBytes, i = 0; boundary < content.length; boundary += pageBytes, i++) {
    content.write("🎵", boundary - 1 - i % 3);
  }
  const files = [{ name: "large.txt", bytes: content.length,
    sha256: createHash("sha256").update(content).digest("hex") }];
  const stageText = (part, buffer) => call(a, "attachment_write_part", {
    ...next, index: 0, part, page: true, data: buffer.toString("base64"),
  });
  const renew = (caller, part) => call(caller, "attachment_renew", { ...layout, index: 0, part });
  fileTransferLimit = undefined;
  // The earlier capacity fixture reused this conversation with empty history.
  now += 120001;
  assert.equal(call(a, "attachment_prepare", { ...layout, files }).status, "prepared");
  assert.throws(() => renew(a, 7));
  now += 120001;
  assert.throws(() => stageText(0, content.subarray(0, pageBytes)));
  assert.equal(call(a, "attachment_prepare", { ...layout, files }).status, "prepared");
  for (let part = 0; part <= 1000; part += 8) {
    const slice = content.subarray(part * 1152, (part + 8) * 1152);
    if (part === 8) assert.throws(() => stageText(part, Buffer.alloc(pageBytes, 65)));
    if (part === 16) {
      for (const invalid of [[0], [0xc2, 0x80], [0xed, 0xa0, 0x80], [0xe0, 0x80, 0x80], [0xf4, 0x90, 0x80, 0x80]]) {
        const broken = Buffer.from(slice);
        broken.set(invalid, 5);
        assert.throws(() => stageText(part, broken));
      }
    }
    if (part === 1000) assert.throws(() => stageText(part, Buffer.from([0xe0])));
    assert.equal(stageText(part, slice).status, "staged");
    if (part === 0) {
      now += 90000;
      assert.throws(() => renew(b, 7));
      fileTransferLimit = "1";
      assert.equal(renew(a, 7).status, "attachment_too_large");
      fileTransferLimit = undefined;
      assert.equal(renew(a, 7).status, "renewed");
      assert.throws(() => renew(a, 7));
      now += 90000;
    }
  }
  const published = call(a, "attachment_publish", { ...layout, index: 0, part: 1000 });
  assert.equal(published.status, "sent");
  const readPage = part => call(b, "attachment_read", { slot: next.slot, sequence: published.receipts[0].sequence, part, page: true });
  assert.throws(() => readPage(1));
  const pageDigest = createHash("sha256");
  for (let part = 0; part <= 1000; part += 8) pageDigest.update(readPage(part).data, "base64");
  assert.equal(pageDigest.digest("hex"), files[0].sha256);
  const digest = createHash("sha256");
  for (let part = 0; part <= 1000; part++) {
    const receipt = call(b, "attachment_read", { slot: next.slot, sequence: published.receipts[0].sequence, part });
    assert.equal(receipt.part, part);
    digest.update(receipt.data, "base64");
  }
  assert.equal(digest.digest("hex"), files[0].sha256);
}
