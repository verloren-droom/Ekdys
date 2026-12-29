import assert from "node:assert/strict";
import { MAX_WIDGET_ITEMS, MAX_WIDGET_LIST_VIEW_BYTES, widgets } from "@ekdys/plugin-sdk";
import { loadHandler } from "./bundle.mjs";

export function checkPreview(source) {
  const run = loadHandler(source);
  let state = null;
  function render(action, value) {
    const event = action ? { action, value } : null;
    const { payload } = JSON.parse(run({ widgetVersion: 1, state, event, granted: [] }));
    const next = widgets.parseSnapshot(JSON.stringify(payload));
    if (state && !event) assert.deepEqual(next.state, state);
    state = next.state;
    return next.view;
  }
  assert.equal(render().items[0].text, "Hello!");
  for (const value of ["Hello 2", "Hello 3", "Hello 4"]) render("send-message", value);
  const withdrawn = render("retract", "m4");
  assert.equal(withdrawn.items.at(-1).text, null);
  assert.notEqual(withdrawn.navigation.items[0].detail, "Hello 4");
  assert(render("conversation-options").actions.some(item => item.id === "search-history"));
  render("search-history");
  const found = render("search-text", "ＨＥＬＬＯ");
  assert.deepEqual(found.navigation.items.map(item => item.id), ["m3", "m2", "more"]);
  assert.deepEqual(render().navigation, found.navigation);
  assert.equal(found.trayLabel, "Search messages");
  assert.equal(found.localizations.zh.labels["entry.more"], "更早的结果");
  const last = render("search-match", "more");
  assert.deepEqual(last.navigation.items.map(item => item.id), ["m1"]);
  assert.equal(last.localizations.zh.labels["entry.more"], undefined);
  assert.equal(last.localizations.zh.labels["entry.m1.detail"], undefined);
  assert.equal(render("search-match", "m1").items[0].text, "Hello!");
  render("conversation-options");
  render("search-history");
  assert.deepEqual(render("search-text", "Hello 4").navigation.items, []);
  assert.equal(render("close-search").items.length, 4);
}

export function checkClient(source) {
  assert.doesNotMatch(source, /Hello!|Alex/);
  const run = loadHandler(source);
  const granted = ["client.account.invoke", "client.notification.show"];
  const handle = input => run({ granted, ...input });
  function invoke(state, event) {
    return widgets.parseSnapshot(JSON.stringify(JSON.parse(handle({ widgetVersion: 1, state, event })).payload));
  }
  const initial = invoke(null, null);
  assert.deepEqual(initial.view.navigation.toolbarActions, []);
  assert.throws(() => invoke(initial.state,{action:"create-group"}));
  const account={id:"user:"+"a".repeat(32), requestId:"1".repeat(32)};
  for(const action of ["create-group","add-contacts"]){
    let input={widgetVersion:1,state:null,event:{action},account};
    let payload=JSON.parse(handle(input)).payload;
    if(payload.accountRequest) payload=JSON.parse(handle({...input,accountResult:{status:"read",value:JSON.stringify({entries:[],nextAfter:null})}})).payload;
    assert.equal(widgets.parseSnapshot(JSON.stringify(payload)).view.dialog.blocked,false);
  }
  const id="d".repeat(32), author="b".repeat(32), caller=account.id.slice(5);
  const entry="group:"+id;
  function reply(snapshot, action, status, value, item) {
    if (value && Object.hasOwn(value, "latestSequence")) value = { maxBytes: 2 ** 30, maxCount: 4, formatMask: 191, ...value };
    const accountResult = value === undefined ? { status } : { status, value: JSON.stringify(value) };
    return JSON.parse(handle({
      widgetVersion: 1, state: snapshot.state, event: action ? { action, value: item } : null, account, accountResult,
    })).payload;
  }
  const checked = payload => widgets.parseSnapshot(JSON.stringify(payload));
  function render(state,event,value) {
    return checked(reply({ state }, event?.action, "read", value, event?.value));
  }
  const list=render(null,null,{entries:[{key:entry,pinned:false,muted:false,unreadCount:1}],incoming:2,nextAfter:entry});
  assert.deepEqual(list.view.badge,{count:3});
  assert.deepEqual(list.view.shortcutActions, ["create-group", "requests"]);
  assert(list.view.navigation.toolbarActions.includes("add-contacts"));
  const firstPeer = {key: "peer:" + author, friendship: 3, pinned: false, muted: false,
    lastMessageAt: 100, lastMessageSequence: 4, unreadCount: 1};
  const notificationDirectory = entries => ({entries, incoming: 0, nextAfter: null});
  const baseline = render(null, null, notificationDirectory([firstPeer]));
  assert.equal(baseline.view.notificationAction, undefined);
  for (const id of ["action.next-page", "action.older-messages", "action.notify-new-messages", "input", "attachments.label"]) {
    assert.equal(baseline.view.localizations.zh.labels[id], undefined);
  }
  const freshPeer = {...firstPeer, lastMessageAt: 101, lastMessageSequence: 5, unreadCount: 2};
  const syncEvent = {action: "sync-active-view"};
  const withoutNotifications = checked(JSON.parse(handle({
    widgetVersion: 1, state: baseline.state, event: syncEvent, account, granted: ["client.account.invoke"],
    accountResult: { status: "read", value: JSON.stringify(notificationDirectory([freshPeer])) },
  })).payload);
  assert.equal(withoutNotifications.view.notificationAction, undefined);
  assert.equal(withoutNotifications.view.actions.some(action => action.device === "client.notification.show"), false);
  const notificationView = render(baseline.state, syncEvent, notificationDirectory([freshPeer]));
  assert.equal(notificationView.view.notificationAction, "notify-new-messages");
  assert.equal(notificationView.view.actions.find(action => action.id === notificationView.view.notificationAction).device,
    "client.notification.show");
  assert.equal(render(notificationView.state, syncEvent, notificationDirectory([freshPeer])).view.notificationAction, undefined);
  assert.equal(render(baseline.state, syncEvent, notificationDirectory([{...freshPeer, muted: true}])).view.notificationAction, undefined);
  assert.equal(render(baseline.state, syncEvent, notificationDirectory([{...freshPeer, unreadCount: 1}])).view.notificationAction, undefined);
  const delivered = checked(JSON.parse(handle({
    widgetVersion: 1, state: notificationView.state, account,
    event: {action: notificationView.view.notificationAction, deviceResult: {status: "unknown"}},
  })).payload);
  assert.equal(delivered.view.notificationAction, undefined);
  const friend = render(baseline.state, {action: "conversation", value: baseline.view.navigation.items[0].id}, {
    messages: [], unreadCount: 0, nextBefore: null, nextAfter: null, readThrough: 0, latestSequence: 0,
  });
  const transferToken = "e".repeat(32);
  assert(friend.view.attachments.formats.includes("jpeg"));
  const sendAttachment = friend.view.attachments.send;
  const started = checked(reply(friend, sendAttachment, "read", { slot: 1 },
    JSON.stringify(["start", transferToken, 1])));
  const media = { bytes: 4609, sha256: "f".repeat(64), name: "clip.mp4" };
  const prepared = checked(reply(started, sendAttachment, "committed", { status: "prepared" },
    JSON.stringify(["prepare", transferToken, [media]])));
  const writePart = data => intent(prepared, sendAttachment,
    JSON.stringify(["write-part", transferToken, 0, 4, data]));
  assert.deepEqual(writePart("AB=="), { actionRejected: true });
  assert.equal(JSON.parse(writePart("AA==").accountRequest).operation, "attachment_write_part");
  const acknowledged = (status, result) => reply(prepared, sendAttachment, status, result,
    JSON.stringify(["write-part", transferToken, 0, 4, "AA=="]));
  assert.deepEqual(acknowledged("committed", { status: "staged", index: 0, part: 4 }), { attachmentStaged: true });
  assert.deepEqual(acknowledged("read", { status: "attachment_too_large" }), { actionRejected: "file_transfer_too_large" });
  const published = { status: "sent", receipts: [{
    status: "sent", sequence: 1, attachment: { ...media, slot: 1, paged: true },
  }] };
  const publishReply = body => reply(prepared, sendAttachment, "committed", body,
    JSON.stringify(["send", transferToken]));
  const different = structuredClone(published);
  different.receipts[0].attachment.sha256 = "0".repeat(64);
  assert.deepEqual(publishReply(different), { actionRejected: true });
  const publishedView = checked(publishReply(published));
  assert.equal(publishedView.view.items[0].attachmentName, media.name);
  assert.equal(publishedView.view.items[0].canQuote, true);
  const replyToAttachment = { widgetVersion: 1, state: publishedView.state, account,
    event: { action: "send-message", value: "Reply to clip", quote: { id: "m1" } } };
  assert.equal(JSON.parse(JSON.parse(handle(replyToAttachment)).payload.accountRequest).replyTo, 1);
  const replyView = checked(JSON.parse(handle({ ...replyToAttachment,
    accountResult: { status: "committed", value: JSON.stringify({ status: "sent", sequence: 2, sentAt: 101 }) },
  })).payload);
  assert.equal(replyView.view.items[1].quote.text, media.name);
  assert.deepEqual(JSON.parse(handle({ ...replyToAttachment, event: { ...replyToAttachment.event,
    quote: { id: "m1", range: { start: 0, end: 2 } } },
  })).payload, { actionRejected: true });
  const friendOptions = checked(intent(friend, "conversation-options"));
  assert.equal(friendOptions.view.dialog.title, "Chat settings");
  assert.equal(friendOptions.view.localizations.zh.labels["dialog.title"], "聊天设置");
  assert.equal(friendOptions.view.actions.find(action => action.id === "remove-friend").destructive, true);
  assert.deepEqual(intent(friendOptions, "confirm-remove-friend"), {actionRejected: true});
  const confirming = checked(intent(friendOptions, "remove-friend"));
  assert.deepEqual(JSON.parse(intent(confirming, "confirm-remove-friend").accountRequest), {
    operation: "friend_remove", peer: "user:" + author, friendship: 3,
  });
  const removed = checked(reply(confirming, "confirm-remove-friend", "committed", {status: "none"}));
  assert.equal(removed.view.navigation.items.length, 0);
  const later = render(list.state, {action: "next-page"}, {
    entries: [
      {key: "peer:" + author, pinned: false, muted: false, unreadCount: 3},
      {key: "peer:" + id, pinned: false, muted: true, unreadCount: 4},
    ], incoming: 2, nextAfter: null,
  });
  assert.deepEqual(later.view.badge, {count: 6});
  assert.equal(later.view.navigation.items[1].unreadCount, 4);
  const saturated = render(list.state, {action: "next-page"}, {
    entries: [{key: "peer:" + author, pinned: false, muted: false, unreadCount: 999999}],
    incoming: 0, nextAfter: null,
  });
  assert.deepEqual(saturated.view.badge, {count: 999999});
  const unselectedAdd = checked(intent(list, "add-contacts"));
  assert.deepEqual(unselectedAdd.view.badge, {count: 3});
  const accountDenied = checked(reply(list, "next-page", "denied"));
  assert.equal(accountDenied.view.badge, undefined);
  assert.deepEqual(list.view.actions.map(({icon}) => icon), ["groupAdd", "personAdd", "inbox", "more"]);
  checkFriendRequests({ list, peer: "user:" + author, checked, intent, reply });
  const selected=render(list.state,{action:"conversation",value:list.view.navigation.items[0].id},{
    name:"Group",messages:[{sequence:1,sender:"user:"+author,text:"Hi @"+caller}],
    accountNames:{["user:"+author]:"Alex",["user:"+caller]:"Alex"},
    members:[author],unreadCount:1,readThrough:0,nextBefore:null,nextAfter:null,latestSequence:1,
  });
  assert.equal(selected.view.items[0].sender, "Alex");
  assert.equal(selected.view.items[0].senderId, "user:" + author);
  assert.equal(selected.view.items[0].side, "incoming");
  assert.deepEqual(selected.view.input.suggestions,[{label:"Alex", value:"@"+author}]);
  assert.equal(selected.view.navigation.items.find(item => item.id === selected.view.navigation.selected).group, true);
  assert.deepEqual(selected.view.navigation.headerActions, ["conversation-options"]);
  assert.equal(selected.view.input.maxBytes, 576);
  const retained = render(list.state, {action:"conversation", value:list.view.navigation.items[0].id}, {
    name:"Group", messages:[
      {sequence:1, sender:"user:"+author, text:null},
      {sequence:2, sender:"user:"+caller, text:"Retained", reference:{sequence:1, sender:"user:"+author}},
    ],
    deletedAccountIds:["user:"+author], members:[caller], unreadCount:0,
    readThrough:2, nextBefore:null, nextAfter:null, latestSequence:2,
  });
  assert.equal(retained.view.items[0].sender, "Deleted account");
  assert.equal(retained.view.items[0].senderId, "user:" + author);
  assert.equal(retained.view.items[1].quote.author, "Deleted account");
  assert.equal(retained.view.localizations.en.labels["item.m1.sender"], "Deleted account");
  assert.equal(retained.view.localizations.zh.labels["item.m1.sender"], "已注销账号");
  assert.equal(retained.view.localizations.zh.labels["item.m2.quote-author"], "已注销账号");
  const formerMember = render(list.state, {action:"conversation", value:list.view.navigation.items[0].id}, {
    name:"Group", messages:[{sequence:1, sender:"user:"+author, text:"Original"}],
    deletedAccountIds:["user:"+author], members:[], unreadCount:0,
    readThrough:1, nextBefore:null, nextAfter:null, latestSequence:1,
  });
  const replyToFormer = checked(JSON.parse(handle({
    widgetVersion:1, state:formerMember.state, account,
    event:{action:"send-message", value:"Reply", quote:{id:"m1", range:{start:0,end:1}}},
    accountResult:{status:"committed",value:JSON.stringify({sequence:2,status:"sent"})},
  })).payload);
  assert.equal(replyToFormer.view.localizations.zh.labels["item.m2.quote-author"],"已注销账号");
  assert.equal(replyToFormer.view.items[1].quote.text, "O");
  const sync = selected.view.syncAction;
  assert.deepEqual(JSON.parse(intent(selected, sync).accountRequest),
    {operation: "conversation_window", group: id, before: null});
  const updated = render(selected.state, {action: sync}, {
    name:"Group",messages:[{sequence:2,sender:"user:"+author,text:"New from another client"}],
    members:[author],unreadCount:2,readThrough:0,nextBefore:2,nextAfter:null,latestSequence:2,
  });
  assert.equal(updated.view.items.at(-1).text, "New from another client");
  assert.equal(updated.view.navigation.selected, selected.view.navigation.selected);
  assert.deepEqual(JSON.parse(intent(updated, sync).accountRequest),
    {operation: "conversation_list", after: null, requests: true, details: true});
  const requests = render(selected.state, {action: "requests"}, {entries: [], nextAfter: null});
  assert.equal(requests.view.dialog.tabs.selected, "received-friend-requests");
  assert.deepEqual(requests.view.badge, selected.view.badge);
  const directory = {
    entries: selected.state.entries, incoming: selected.state.incoming, nextAfter: selected.state.nextAfter,
  };
  const afterClosing = render(requests.state, {action: "close-dialog"}, directory);
  assert.equal(afterClosing.view.navigation.selected, selected.view.navigation.selected);
  assert.deepEqual(afterClosing.view.items, selected.view.items);
  const changedWhileOpen = render(requests.state, {action: "close-dialog"}, {
    ...directory, entries: directory.entries.map(entry => ({...entry, lastMessagePreview: null})),
  });
  assert.equal(changedWhileOpen.view.navigation.selected, null);
  const menu = snapshot => checked(intent(snapshot, "conversation-options"));
  const peers = Array.from({length:16}, (_, i) => ({
    peer: "user:" + (i+1).toString(16).padStart(32,"0"), status:"friend", friendship:i+1,
  }));
  const firstFriends = {entries:peers.slice(0,12),nextAfter:peers[11].peer};
  const opened = checked(reply(selected,"create-group","read",firstFriends));
  assert.deepEqual(opened.view.dialog.picker.selected, []);
  assert.equal(opened.view.navigation.items.length, 12);
  assert.equal(opened.view.actions.at(-1).id, "more-friends");
  assert.equal(opened.view.items, undefined);
  assert.equal(opened.view.localizations.zh.labels["entry.groups"], undefined);
  let choosing = checked(intent(opened, "select-member", "f1"));
  choosing = checked(intent(choosing, "select-member", "f0"));
  const unchanged = structuredClone(choosing);
  const more = JSON.parse(intent(choosing, "more-friends").accountRequest);
  assert.deepEqual(more, {operation:"friend_list",status:"friend",after:firstFriends.nextAfter});
  for (const entries of [[peers[11]], [peers[13], peers[12]], [peers[12], peers[12]]]) {
    assert.deepEqual(reply(choosing, "more-friends", "read", {entries,nextAfter:null}),
      {actionRejected:true});
  }
  assert.deepEqual(choosing, unchanged);
  choosing = checked(reply(choosing, "more-friends", "read", {entries:peers.slice(12),nextAfter:null}));
  assert.deepEqual(choosing.view.dialog.picker.selected, ["f1","f0"]);
  assert.equal(choosing.view.localizations.zh.labels["action.more-friends"], undefined);
  for (let i=2; i<15; ++i) choosing = checked(intent(choosing, "select-member", "f"+i));
  assert.deepEqual(intent(choosing, "select-member", "f15"), {actionRejected:true});
  const longName = '"'.repeat(80);
  const create = intent(choosing, "group-name", longName).accountRequest;
  assert(Buffer.byteLength(create) > 512 && Buffer.byteLength(create) <= 2048);
  assert.deepEqual(JSON.parse(create).invitees,[peers[1],peers[0], ...peers.slice(2,15)].map(p=>p.peer));
  assert.equal(checked(intent(choosing, "select-member", "f1")).view.dialog.picker.selected.length,14);
  const add = checked(intent(selected, "add-contacts"));
  assert.equal(add.state.friends, undefined);
  assert.equal(add.view.localizations.zh.labels["dialog.filter"], undefined);
  assert.equal(add.view.localizations.zh.labels["action.more-contact-results"], undefined);
  assert.deepEqual(add.view.badge, selected.view.badge);
  assert.deepEqual(JSON.parse(intent(add, "contact-query", "BBB").accountRequest),
    {operation: "friend_list", query: "bbb", after: null});
  const candidates = render(add.state, {action: "contact-query", value: "bbb"}, {
    entries: [{peer: "user:" + author, status: "friend", friendship: 1}], nextAfter: null,
  });
  assert.equal(candidates.view.navigation.items.at(-1).detail, "Already friends");
  assert.deepEqual(candidates.view.badge, selected.view.badge);
  assert.equal(candidates.view.navigation.entryActions, undefined);
  const accountId = "user:" + author;
  const addable = render(add.state, {action:"contact-query", value:author}, {
    status:"none", accountNames:{[accountId]:"Alex"},
  });
  const row = addable.view.navigation.items.at(-1);
  assert.equal(row.accountId, accountId);
  assert.deepEqual(JSON.parse(intent(addable, "request-friend", row.id).accountRequest),
    {operation:"friend_request",peer:accountId});
  const waiting = checked(reply(addable, "request-friend", "committed", {status:"outgoing",invitation:2}, row.id));
  assert.equal(waiting.view.navigation.items.at(-1).id, row.id);
  assert.deepEqual(JSON.parse(intent(waiting, "withdraw-friend-request", row.id).accountRequest),
    {operation:"friend_cancel",peer:accountId,invitation:2});
  const cancelledRequest = checked(reply(waiting, "withdraw-friend-request", "committed", {status:"none"}, row.id));
  assert.equal(cancelledRequest.view.navigation.entryActions[0].id, "request-friend");
  const groupForm = checked(intent(add, "search-category", "groups"));
  assert.deepEqual(JSON.parse(intent(groupForm, "contact-query", "Group").accountRequest),
    {operation: "conversation_list", details: true, query: "group", after: null});
  assert.equal(render(groupForm.state, {action: "contact-query", value: "Group"}, {
    entries: [], nextAfter: null,
  }).view.text, "No results");
  assert.equal(checked(reply(groupForm, "contact-query", "rejected", undefined, id)).view.text,
    "No results");
  const options = menu(selected);
  const mute = "toggle-conversation-mute";
  const savedPreference = { status: "saved", entry: { key: entry, group: id, pinned: true, muted: true } };
  const pin = "toggle-conversation-pin";
  const closeOptions = snapshot => checked(intent(snapshot, "return-to-chat"));
  assert.deepEqual(intent(selected, mute, "true"), { actionRejected: true });
  assert.equal(options.view.settings.find(setting => setting.id === mute).enabled, false);
  assert.deepEqual(intent(options, mute, "unexpected"), { actionRejected: true });
  assert.deepEqual(JSON.parse(intent(options, mute, "true").accountRequest), {
    operation: "conversation_save", group: id, muted: true,
  });
  assert.deepEqual(reply(options, mute, "committed", {
    ...savedPreference, entry: { ...savedPreference.entry, key: "group:" + author },
  }, "true"), { actionRejected: true });
  assert.deepEqual(reply(options, mute, "read", {
    ...savedPreference, entry: { ...savedPreference.entry, muted: false },
  }, "true"), { actionRejected: true });
  const full = checked(reply(options, mute, "read", { status: "full" }, "true"));
  assert.deepEqual(full.view.badge, { count: 3 });
  assert.equal(full.view.localizations.zh.text, "已达会话保存上限。");
  const muted = checked(reply(options, mute, "committed", savedPreference, "true"));
  assert.deepEqual(muted.view.badge, { count: 2 });
  assert.equal(muted.view.localizations.zh.labels[`setting.${mute}`], "消息免打扰");
  assert.equal(muted.view.settings.find(setting => setting.id === mute).enabled, true);
  const quietChat = closeOptions(muted);
  assert.equal(quietChat.view.navigation.items[0].indicator.icon, "bellOff");
  assert.equal(quietChat.view.navigation.items[0].unreadCount, 1);
  assert.equal(quietChat.view.statusItems[0].count, 2);
  assert.deepEqual(quietChat.view.navigation.pinned, [quietChat.view.navigation.items[0].id]);
  assert.deepEqual(JSON.parse(intent(muted, mute, "false").accountRequest), {
    operation: "conversation_save", group: id, muted: false,
  });
  const unmuted = closeOptions(checked(reply(muted, mute, "committed", {
    ...savedPreference, entry: { ...savedPreference.entry, muted: false },
  }, "false")));
  assert.deepEqual(unmuted.view.badge, { count: 3 });
  assert.equal(unmuted.view.navigation.items[0].indicator, undefined);
  const confirmedUnpin = closeOptions(checked(reply(muted, pin, "committed", {
    ...savedPreference, entry: { ...savedPreference.entry, pinned: false },
  }, "false")));
  assert.equal(confirmedUnpin.view.navigation.pinned, undefined);
  assert.deepEqual(confirmedUnpin.view.badge, { count: 2 });
  assert(!options.view.actions.some(action => action.id === "remove-friend"));
  const memberDetails = {status:"member",name:"Group",role:"member",members:[
    {id:"user:"+author,role:"owner"}, {id:account.id,role:"member"},
  ]};
  assert.deepEqual(JSON.parse(intent(options,"group-details").accountRequest),{operation:"group_status",group:id});
  const details = render(options.state,{action:"group-details"},memberDetails);
  assert.equal(details.view.items[1].text,"Owner · User-"+author.slice(0, 8));
  assert.equal(details.view.localizations.zh.labels["item.member-0"],"群主 · User-"+author.slice(0, 8));
  assert.equal(details.view.localizations.zh.labels["dialog.title"], undefined);
  assert.equal(details.view.localizations.zh.labels["input"], undefined);
  assert(details.view.actions.some(action => action.id === "leave-group"));
  assert.deepEqual(intent(details,"rename-group"),{actionRejected:true});
  assert.deepEqual(intent(details,"disband-group"),{actionRejected:true});
  const leaving = widgets.parseSnapshot(JSON.stringify(intent(details,"leave-group")));
  assert.deepEqual(JSON.parse(intent(leaving,"confirm-group-exit").accountRequest),{operation:"group_leave",group:id});
  assert.equal(leaving.view.localizations.zh.labels["item.member-0"], undefined);
  const cancelled = widgets.parseSnapshot(JSON.stringify(intent(leaving,"cancel-group-edit")));
  assert.deepEqual(cancelled.view.items,details.view.items);
  const left = widgets.parseSnapshot(JSON.stringify(JSON.parse(handle({
    widgetVersion:1,state:leaving.state,event:{action:"confirm-group-exit"},account,
    accountResult:{status:"committed",value:'{"status":"left"}'},
  })).payload));
  assert.deepEqual(left.view.navigation.items,[]);
  assert.deepEqual(left.view.items,[]);
  const ownerDetails = {...memberDetails,role:"owner",members:[{id:account.id,role:"owner"},{id:"user:"+author,role:"member"}]};
  const owner = render(options.state,{action:"group-details"},ownerDetails);
  assert.deepEqual(intent(owner,"leave-group"),{actionRejected:true});
  const admin = render(options.state,{action:"group-details"},{
    ...memberDetails,role:"admin",members:[memberDetails.members[0],{id:account.id,role:"admin"}],
  });
  assert(admin.view.actions.some(action => action.id === "rename-group"));
  assert(admin.view.actions.some(action => action.id === "leave-group"));
  assert.deepEqual(intent(admin,"disband-group"),{actionRejected:true});
  assert(!details.view.actions.some(action => action.id === "open-group-admission"));
  assert.deepEqual(intent(details, "open-group-admission"), { actionRejected: true });
  assert(!details.view.actions.some(action => action.id === "manage-group-members"));
  assert.deepEqual(intent(details, "manage-group-members"), { actionRejected: true });
  checkGroupAdmission({ id, owner, admin, checked, intent, reply });
  checkMemberManagement({ id, owner, ownerDetails, memberDetails, admin, checked, intent, reply });
  const fullGroup = render(options.state,{action:"group-details"},{
    ...ownerDetails,members:[ownerDetails.members[0],...Array.from({length:15},(_,i) => ({
      id:"user:"+(i+1).toString(16).padStart(32,"0"),role:"member",
    }))],
  });
  let memberPage = fullGroup;
  const shown = [];
  for (const page of [0, 1]) {
    assert.equal(memberPage.view.items.length, 9);
    assert.equal(memberPage.view.actions.length, 6);
    shown.push(...memberPage.view.items.slice(1).map(row => row.id));
    if (page === 0) memberPage = checked(intent(memberPage, "more-group-members"));
  }
  assert.equal(new Set(shown).size,16);
  assert.deepEqual(intent(memberPage,"more-group-members"),{actionRejected:true});
  const firstManagementPage = checked(intent(fullGroup, "manage-group-members"));
  let managementPage = firstManagementPage;
  const manageable = [];
  for (let page = 0; page < 4; page++) {
    assert(managementPage.view.actions.length <= 8);
    manageable.push(...managementPage.view.actions.filter(({ id }) => id.startsWith("manage-member-"))
      .map(({ id }) => id));
    if (page < 3) managementPage = checked(intent(managementPage, "more-managed-members"));
  }
  assert.equal(new Set(manageable).size, 15);
  assert.deepEqual(intent(managementPage, "more-managed-members"), { actionRejected: true });
  assert.deepEqual(checked(intent(checked(intent(firstManagementPage, "more-managed-members")),
    "previous-managed-members")), firstManagementPage);
  const renaming = widgets.parseSnapshot(JSON.stringify(intent(owner,"rename-group")));
  assert.deepEqual(JSON.parse(intent(renaming,"group-new-name"," New name ").accountRequest),
    {operation:"group_rename",group:id,name:"New name"});
  const renamed = render(renaming.state,{action:"group-new-name",value:"New name"},{...ownerDetails,name:"New name"});
  const back = widgets.parseSnapshot(JSON.stringify(intent(renamed,"return-to-chat")));
  assert.equal(back.view.navigation.items[0].label,"New name");
  assert.equal(back.view.items[0].text,selected.view.items[0].text);
  const disbanding = widgets.parseSnapshot(JSON.stringify(intent(renamed,"disband-group")));
  assert.deepEqual(JSON.parse(intent(disbanding,"confirm-group-exit").accountRequest),{operation:"group_disband",group:id});
  const searching = checked(intent(options,"search-history"));
  const query = JSON.parse(intent(searching,"search-text","Hi").accountRequest);
  assert.deepEqual(query,{operation:"search",group:id,query:"Hi",before:null});
  const found = render(searching.state,{action:"search-text",value:"Hi"},{messages:[{sequence:4,text:"Hi"}],nextBefore:4});
  assert.deepEqual(JSON.parse(intent(found,"search-match","more").accountRequest),{...query,before:4});
  assert.deepEqual(JSON.parse(intent(found,"search-match","m4").accountRequest),{operation:"conversation_window",group:id,around:4});
  assert.deepEqual(intent(found,"search-match","m5"),{actionRejected:true});
  const page = (first, last) => ({
    name: "Group", members: [author], unreadCount: 2, readThrough: 14,
    latestSequence: 16, nextBefore: first === 1 ? null : first, nextAfter: last === 16 ? null : last,
    messages: Array.from({ length: last - first + 1 }, (_, index) => ({
      sequence: first + index, sender: "user:" + author, text: "History",
    })),
  });
  const located = render(found.state, { action: "search-match", value: "m4" }, page(3, 4));
  assert.equal(located.view.actions.length, 8);
  for (const id of ["next-page", "older-messages", "newer-messages", "conversation-options"]) {
    assert(located.view.actions.some(action => action.id === id));
  }
  assert.equal(located.view.localizations.zh.labels["action.newer-messages"], "较新消息");
  assert.deepEqual(JSON.parse(intent(located,"newer-messages").accountRequest),{
    operation:"conversation_window",group:id,after:4,
  });
  const next = render(located.state, { action: "newer-messages" }, page(5, 6));
  assert.deepEqual(next.view.items.map(({ id }) => id), ["m5", "m6"]);
  assert.deepEqual(JSON.parse(intent(next,"older-messages").accountRequest),{
    operation:"conversation_window",group:id,before:5,
  });
  assert.equal(next.state.readThrough, 14);
  const stillLocated = render(located.state, { action: "send-message", value: "From history" }, {
    status: "sent", sequence: 17, sentAt: Date.UTC(2026, 10, 27),
  });
  assert.deepEqual(stillLocated.view.items.map(({ id }) => id), ["m3", "m4"]);
  assert.equal(stillLocated.view.localizations.zh.text, "已发送，可在会话下方打开最新消息。");
  assert.equal(JSON.parse(intent(stillLocated,"newer-messages").accountRequest).after, 4);
  assert(!menu(next).view.actions.some(({id}) => id === "latest-messages"));
  assert.deepEqual(JSON.parse(intent(next,"latest-messages").accountRequest),{
    operation:"conversation_window",group:id,before:null,acknowledge:true,
  });
  let combined = render(next.state, { action: "latest-messages" }, page(15, 16));
  assert.deepEqual(intent(combined,"newer-messages"),{actionRejected:true});
  for (let first = 13; first >= 3; first -= 2) {
    combined = render(combined.state, { action: "older-messages" }, page(first, first + 1));
  }
  assert.equal(combined.view.items.length, 12);
  assert.equal(combined.view.items.at(-1).id, "m14");
  assert.equal(JSON.parse(intent(combined,"newer-messages").accountRequest).after,14);
  const returned = render(combined.state, { action: "newer-messages" }, page(15, 16));
  assert.deepEqual(returned.view.items.map(({ id }) => id), ["m15", "m16"]);
  assert(!returned.view.actions.some(({ id }) => id === "newer-messages"));
  function history(first, last, body) {
    const result = page(first, last);
    for (const message of result.messages) message.text = body;
    return result;
  }
  function fillHistory(body) {
    let current = render(next.state, {action: "latest-messages"}, history(15, 16, body));
    for (let first = 13; first >= 1; first -= 2) {
      current = render(current.state, {action: "older-messages"}, history(first, first + 1, body));
      assert(Buffer.byteLength(JSON.stringify(current.view)) <= MAX_WIDGET_LIST_VIEW_BYTES);
      assert.equal(current.view.items[0].id, "m" + first);
      assert.deepEqual(current.view.items.map(row => row.id), current.state.messages.map(row => row.id));
    }
    return current;
  }
  // The same number of input bytes can consume different amounts on the wire.
  // Short unescaped rows fill the window, while quoted rows leave a cursor.
  const plain = fillHistory("x".repeat(576));
  assert.equal(plain.view.items.length, MAX_WIDGET_ITEMS);
  const escaped = '"'.repeat(576);
  let cursor = fillHistory(escaped);
  assert(cursor.view.items.length < MAX_WIDGET_ITEMS);
  assert.equal(cursor.state.nextBefore, null);
  const visible = cursor.view.items.map(row => row.id);
  while (cursor.state.nextNewer !== null) {
    const after = JSON.parse(intent(cursor, "newer-messages").accountRequest).after;
    assert.equal(after, visible.length);
    cursor = render(cursor.state, {action:"newer-messages"},
      history(after + 1, Math.min(16, after + 2), escaped));
    visible.push(...cursor.view.items.map(row => row.id));
  }
  assert.deepEqual(visible, Array.from({length:16}, (_,i) => "m" + (i + 1)));
  const sentTail = render(plain.state, {action:"latest-messages"}, history(15, 16, escaped));
  let tail = sentTail;
  for (let sequence = 17; sequence <= 28; sequence++) {
    tail = render(tail.state, {action:"send-message", value:escaped}, {status:"sent", sequence});
    assert.equal(tail.view.items.at(-1).id, "m" + sequence);
    assert.equal(tail.state.nextNewer, null);
  }
  assert(tail.view.items.length < MAX_WIDGET_ITEMS);
  assert.equal(JSON.parse(intent(tail, "older-messages").accountRequest).before,
    29 - tail.view.items.length);
  const incoming = selected.view.items[0];
  const revoked = JSON.parse(handle({widgetVersion:1,state:selected.state,account,event:{action:"latest-messages"},
    accountResult:{status:"denied"}})).payload;
  assert.deepEqual(revoked.view.navigation.toolbarActions,[]);
  assert.equal(revoked.state,null);
  assert.deepEqual(incoming.highlights, [{start:3,end:36}]);
  assert.equal(incoming.emphasized, undefined);
  assert.equal(incoming.menuAction.id, "mark-read");
  assert.deepEqual(selected.view.badge, {count:3});
  function intent(snapshot, action, item) {
    return JSON.parse(handle({widgetVersion:1, state:snapshot.state, event:{action,value:item},account})).payload;
  }
  assert.deepEqual(JSON.parse(intent(selected,"mark-read",incoming.id).accountRequest), {operation:"mark_read",group:id,through:1});
  assert.deepEqual(intent(selected,"retract",incoming.id), {actionRejected:true});
  const read = render(selected.state,{action:"mark-read",value:incoming.id},{readThrough:1,unreadCount:0});
  assert.equal(read.view.items[0].menuAction,undefined);
  assert.deepEqual(read.view.badge, {count:2});
  const maxText = '"'.repeat(576);
  const quote = { id: incoming.id, range: { start: 0, end: 1 } };
  const quotedSend = JSON.parse(handle({
    widgetVersion: 1, state: read.state, account,
    event: { action: "send-message", value: maxText, quote },
  })).payload.accountRequest;
  assert(Buffer.byteLength(quotedSend) <= 2048);
  assert.equal(JSON.parse(quotedSend).text, maxText);
  assert.deepEqual(JSON.parse(quotedSend).quote, quote.range);
  assert.throws(() => intent(read, "send-message", maxText + "x"));
  const sentAt = Date.UTC(2026, 0, 1, 12, 30);
  const send = (state, sequence, time, value) => render(state, {action:"send-message",value}, {
    status: "sent", sequence, sentAt: time,
  });
  const mine = send(read.state, 2, sentAt, "Hello");
  assert.equal(mine.view.items[1].time, "12:30 UTC");
  assert.equal(mine.view.navigation.items[0].lastMessageAt, sentAt);
  assert.equal(mine.view.navigation.items[0].detail, "Hello");
  const masked = render(read.state, { action: "send-message", value: "Hello spam" }, {
    status: "sent", sequence: 2, sentAt, text: "Hello ****",
  });
  assert.equal(masked.view.items[1].text, "Hello ****");
  assert.equal(masked.view.navigation.items[0].detail, "Hello ****");
  const newer = send(mine.state, 3, sentAt + 60_000, "Newer message");
  const replay = send(newer.state, 2, sentAt, "Hello");
  assert.deepEqual(replay.view.items.map(({id}) => id), ["m1", "m2", "m3"]);
  assert.equal(replay.view.navigation.items[0].lastMessageAt, sentAt + 60_000);
  assert.equal(replay.view.navigation.items[0].detail, "Newer message");
  assert.deepEqual(JSON.parse(intent(mine,"retract","m2").accountRequest), {operation:"retract",group:id,sequence:2});
  const expired = render(mine.state,{action:"retract",value:"m2"},{status:"retract_expired",sequence:2});
  assert.equal(expired.view.items[1].text,"Hello");
  const withdrawn = render(mine.state,{action:"retract",value:"m2"},{status:"retracted",sequence:2});
  assert.equal(withdrawn.view.items[1].text,null);
  assert.equal(withdrawn.view.items[1].menuAction,undefined);
  assert.equal(withdrawn.view.navigation.items[0].detail, "Message withdrawn");

}

function checkFriendRequests({ list, peer, checked, intent, reply }) {
  const sent = "sent-friend-requests";
  const received = "received-friend-requests";
  const withdraw = "withdraw-friend-request";
  const empty = { entries: [], nextAfter: null };
  const outgoing = { peer, status: "outgoing", invitation: 7 };
  const request = (snapshot, action, item) => JSON.parse(intent(snapshot, action, item).accountRequest);
  const read = (snapshot, action, page) => checked(reply(snapshot, action, "read", page));
  const actions = snapshot => snapshot.view.actions.map(({ id }) => id);
  assert.deepEqual(request(list, "requests"), { operation: "friend_list", status: "incoming", after: null });
  const inbox = read(list, "requests", empty);
  assert.equal(inbox.view.localizations.zh.navigationEmptyText, "暂无收到的申请");
  assert.deepEqual(request(inbox, sent), { operation: "friend_list", status: "outgoing", after: null });
  assert.deepEqual(reply(inbox, sent, "read", { ...empty, entries: [{ ...outgoing, status: "incoming" }] }),
    { actionRejected: true });
  const outbox = read(inbox, sent, { ...empty, entries: [outgoing] });
  assert.equal(outbox.view.localizations.zh.labels["action." + sent], "发出的申请");
  assert.deepEqual(outbox.view.dialog.tabs, { actions: [received, sent], selected: sent });
  assert.deepEqual(request(outbox, received), { operation: "friend_list", status: "incoming", after: null });
  assert.deepEqual(intent(outbox, "more-requests"), { actionRejected: true });
  const row = outbox.view.navigation.items[0];
  assert.equal(row.accountId, peer);
  assert.deepEqual(outbox.view.navigation.entryActions.map(({ id, items }) => [id, items]), [[withdraw, ["r0"]]]);
  assert.deepEqual(request(outbox, withdraw, row.id), { operation: "friend_cancel", peer, invitation: 7 });
  assert.deepEqual(intent(outbox, "accept-contact", row.id), { actionRejected: true });
  assert.deepEqual(intent(outbox, withdraw, "r1"), { actionRejected: true });
  const stale = checked(reply(outbox, withdraw, "rejected", undefined, row.id));
  assert.equal(stale.view.localizations.zh.text, "这条好友申请已变更或无法处理。");
  assert.deepEqual(actions(stale), ["close-dialog", received, sent]);
  const updatedList = read(stale, "sync-friend-requests", { ...empty, entries: [{ ...outgoing, invitation: 8 }] });
  assert.equal(request(updatedList, withdraw, row.id).invitation, 8);
  assert.deepEqual(reply(updatedList, withdraw, "read", { status: "none" }, row.id), { actionRejected: true });
  const withdrawn = checked(reply(updatedList, withdraw, "committed", { status: "none" }, row.id));
  assert.equal(withdrawn.view.localizations.zh.text, "好友申请已撤回。");
  assert.deepEqual(withdrawn.view.navigation.items, []);
  assert.equal(withdrawn.view.navigation.entryActions, undefined);
  assert.equal(withdrawn.view.localizations.zh.navigationEmptyText, "暂无发出的申请");

  const entries = Array.from({ length: 12 }, (_, index) => ({
    peer: "user:" + (index + 1).toString(16).padStart(32, "0"),
    status: "incoming", invitation: index + 1,
  }));
  const nextAfter = entries.at(-1).peer;
  const firstPage = read(outbox, received, { entries, nextAfter });
  assert.deepEqual(request(firstPage, "more-requests"),
    { operation: "friend_list", status: "incoming", after: nextAfter });
  assert.deepEqual(reply(firstPage, "more-requests", "read", { entries, nextAfter }),
    { actionRejected: true });
  const [accept, decline] = ["accept-contact", "decline-contact"];
  assert.deepEqual(firstPage.view.navigation.entryActions.map(({ id }) => id), [accept, decline]);
  assert.deepEqual(request(firstPage, accept, "r0"), { operation: "friend_accept", peer: entries[0].peer, invitation: 1 });
  assert.deepEqual(request(firstPage, decline, "r1"), { operation: "friend_decline", peer: entries[1].peer, invitation: 2 });
  assert.deepEqual(intent(firstPage, withdraw, "r0"), { actionRejected: true });
  assert.deepEqual(reply(firstPage, accept, "committed", { status: "friend", friendship: 2 }, "r0"), { actionRejected: true });
  const accepted = checked(reply(firstPage, accept, "committed", { status: "friend", friendship: 1 }, "r0"));
  assert.equal(accepted.view.navigation.items.length, entries.length - 1);
  assert.equal(accepted.view.navigation.items[0].accountId, entries[1].peer);
  assert.equal(accepted.state.dialogReturn.incoming, list.state.incoming - 1);
  const declined = checked(reply(accepted, decline, "committed", { status: "none" }, "r0"));
  assert.equal(declined.view.navigation.items[0].accountId, entries[2].peer);

}

function checkMemberManagement({ id, owner, ownerDetails, memberDetails, admin, checked, intent, reply }) {
  const open = "manage-group-members";
  const back = "back-to-group-members";
  const confirm = "confirm-member-change";
  const promote = "promote-group-member";
  const demote = "demote-group-member";
  const remove = "remove-group-member";
  const transfer = "transfer-group";
  const submit = "submit-group-invite";
  const actions = snapshot => snapshot.view.actions.map(({ id }) => id);
  const peer = ownerDetails.members[1].id;
  const at = (snapshot, action, value) => checked(intent(snapshot, action, value));
  const request = (snapshot, action, value) => JSON.parse(intent(snapshot, action, value).accountRequest);
  const roster = at(owner, open);
  const selected = at(roster, "manage-member-0");
  assert.match(selected.view.localizations.zh.labels["item.account"], /成员/u);
  assert.deepEqual(actions(selected), [back, promote, transfer, remove]);
  const adminRoster = at(admin, open);
  assert.deepEqual(actions(adminRoster), ["back-to-group-details", "invite-group-member"]);
  assert.deepEqual(intent(adminRoster, "manage-member-0"), { actionRejected: true });
  assert.deepEqual(intent(selected, confirm), { actionRejected: true });

  const confirming = at(selected, promote);
  assert.deepEqual(at(confirming, back), roster);
  const expected = { group: id, peer, expectedRole: "member" };
  assert.deepEqual(request(confirming, confirm),
    { operation: "group_role", ...expected, role: "admin" });
  assert.deepEqual(reply(confirming, confirm, "read", ownerDetails), { actionRejected: true });
  assert.deepEqual(reply(confirming, confirm, "committed", ownerDetails), { actionRejected: true });
  const denied = checked(reply(confirming, confirm, "rejected"));
  assert.match(denied.view.localizations.zh.text, /群成员操作被拒绝/u);
  assert.deepEqual(request(denied, "back-to-group-details"), { operation: "group_status", group: id });
  const currentAdmin = checked(reply(at(selected, remove), confirm, "committed", {
    ...ownerDetails, role: "admin", members: [
      { ...ownerDetails.members[0], role: "admin" }, { id: "user:" + "c".repeat(32), role: "owner" },
    ],
  }));
  assert.equal(currentAdmin.state.groupPanel.details.role, "admin");
  assert(!actions(at(currentAdmin, back)).includes("manage-member-0"));
  const promotedDetails = { ...ownerDetails, members: [ownerDetails.members[0], { id: peer, role: "admin" }] };
  const promoted = checked(reply(confirming, confirm, "committed", promotedDetails));
  const current = at(at(promoted, back), "manage-member-0");
  assert.deepEqual(actions(current), [back, demote, transfer, remove]);
  assert.deepEqual(request(at(current, demote), confirm),
    { operation: "group_role", ...expected, expectedRole: "admin", role: "member" });
  assert.deepEqual(request(at(current, remove), confirm),
    { operation: "group_remove", ...expected, expectedRole: "admin" });
  const removed = checked(reply(at(current, remove), confirm, "committed", {
    ...ownerDetails, members: [ownerDetails.members[0]],
  }));
  assert(!actions(at(removed, back)).some(id => id.startsWith("manage-member-")));
  const chat = at(checked(reply(at(removed, back), "back-to-group-details", "read", {
    ...ownerDetails, members: [ownerDetails.members[0]],
  })), "return-to-chat");
  assert.equal(chat.view.input.suggestions, undefined);

  const changingOwner = at(selected, transfer);
  assert.deepEqual(request(changingOwner, confirm), { operation: "group_transfer", ...expected });
  const transferred = checked(reply(changingOwner, confirm, "committed", memberDetails));
  assert(!actions(transferred).includes(open));
  assert(actions(transferred).includes("leave-group"));

  const form = at(roster, "invite-group-member");
  const other = "c".repeat(32);
  assert.equal(form.view.input.id, submit);
  assert.deepEqual(intent(form, submit, peer), { actionRejected: true });
  assert.deepEqual(request(form, submit, "user:" + other),
    { operation: "group_invite", group: id, peer: "user:" + other });
  for (const [status, value, text] of [
    ["committed", { status: "invited", invitation: 1 }, "Group invitation saved"],
    ["read", { status: "requested", invitation: 1 }, "This account already has a pending join request."],
    ["read", { status: "full" }, "Member and invitation slots are full."],
  ]) assert.equal(checked(reply(form, submit, status, value, other)).view.text, text);
  assert.deepEqual(reply(form, submit, "read", { status: "invited" }, other), { actionRejected: true });
}

function checkGroupAdmission({ id, owner, admin, checked, intent, reply }) {
  const open = "open-group-admission";
  const refresh = "sync-group-admission";
  const enable = "enable-group-requests";
  const disable = "disable-group-requests";
  const confirm = "confirm-disable-group-requests";
  const next = "more-group-admission";
  const back = "back-to-group-pending";
  const approve = "approve-group-request";
  const decline = "decline-group-request";
  const cancel = "cancel-group-invite";
  const actionIds = snapshot => snapshot.view.actions.map(({ id }) => id);
  const request = (snapshot, action) => JSON.parse(intent(snapshot, action).accountRequest);
  const read = (snapshot, action, value, item) => checked(reply(snapshot, action, "read", value, item));
  const commit = (snapshot, action, value) => checked(reply(snapshot, action, "committed", value));
  const rejected = { actionRejected: true };
  const peer = number => "user:" + number.toString(16).padStart(32, "0");
  const entry = (invitation, status = "requested") => ({ peer: peer(invitation), invitation, status });

  assert(actionIds(owner).includes(open));
  assert.deepEqual(request(owner, open), { operation: "group_pending", group: id, after: 0 });
  const empty = { joinRequestsEnabled: false, entries: [], nextAfter: null };
  const closed = read(owner, open, empty);
  const delegated = read(admin, open, empty);
  assert(!actionIds(delegated).includes(enable));
  assert.deepEqual(intent(delegated, enable), rejected);
  assert.deepEqual(request(closed, enable), { operation: "group_join_settings", group: id, enabled: true });
  assert.equal(commit(closed, enable, { joinRequestsEnabled: true }).state.groupPanel.admission.joinRequestsEnabled, true);
  assert.deepEqual(reply(closed, enable, "read", { joinRequestsEnabled: false }), rejected);

  const entries = [entry(1, "invited"), ...Array.from({ length: 7 }, (_, i) => entry(i + 2))];
  const page = { joinRequestsEnabled: true, entries, nextAfter: 8, accountNames: {[peer(2)]:"小明"} };
  const pending = read(owner, open, page);
  assert.equal(pending.view.actions.length, 7);
  assert.equal(pending.view.syncAction, refresh);
  assert.equal(pending.view.localizations.zh.labels["action.group-pending-2"], "入群申请 · 小明");
  assert.deepEqual(request(pending, refresh), { operation: "group_pending", group: id, after: 0 });
  assert.deepEqual(request(pending, "back-to-group-details"), { operation: "group_status", group: id });
  const unavailable = checked(reply(pending, "back-to-group-details", "rejected"));
  assert.deepEqual(actionIds(unavailable), ["return-to-chat"]);
  assert.deepEqual(unavailable.view.items, []);
  assert.deepEqual(request(unavailable, "sync-group-details"), { operation: "group_status", group: id });
  assert.deepEqual(reply(owner, open, "read", { ...page, nextAfter: 7 }), rejected);
  assert.deepEqual(reply(owner, open, "read", { ...page, entries: [entries[0], entries[0]] }), rejected);
  assert.deepEqual(intent(pending, "group-pending-5"), rejected);
  const secondHalf = checked(intent(pending, next));
  assert(actionIds(secondHalf).includes("group-pending-8"));
  assert.deepEqual(request(secondHalf, next), { operation: "group_pending", group: id, after: 8 });
  const last = read(secondHalf, next, { ...page, entries: [entry(9)], nextAfter: null });
  assert(actionIds(last).includes("group-pending-9"));
  assert(!actionIds(last).includes(next));

  const confirmOff = checked(intent(pending, disable));
  assert.deepEqual(checked(intent(confirmOff, back)), pending);
  assert.deepEqual(request(confirmOff, confirm), { operation: "group_join_settings", group: id, enabled: false });
  const off = commit(confirmOff, confirm, { joinRequestsEnabled: false });
  const relationRows = value => value.map(({ name, ...entry }) => entry);
  assert.deepEqual(relationRows(off.state.groupPanel.admission.entries), [entries[0]]);
  const invitation = checked(intent(pending, "group-pending-1"));
  assert.deepEqual(request(invitation, cancel), {
    operation: "group_cancel", group: id, peer: peer(1), invitation: 1,
  });
  assert(!actionIds(commit(invitation, cancel, { status: "cancelled" })).includes("group-pending-1"));

  const managing = read(admin, open, page);
  assert(actionIds(managing).includes("group-pending-2"));
  assert(!actionIds(managing).includes(disable));
  assert.deepEqual(intent(managing, disable), rejected);
  const review = checked(intent(managing, "group-pending-2"));
  assert.deepEqual(request(review, approve), {
    operation: "group_join_review", group: id, peer: peer(2), invitation: 2, approved: true,
  });
  assert.deepEqual(request(review, decline), { ...request(review, approve), approved: false });
  const stale = checked(reply(review, approve, "rejected"));
  assert.deepEqual(relationRows(stale.state.groupPanel.admission.entries), entries);
  assert(!actionIds(stale).includes(approve));
  assert.deepEqual(request(stale, back), { operation: "group_pending", group: id, after: 0 });
  assert.deepEqual(reply(review, approve, "read", { status: "approved" }), rejected);
  const full = read(review, approve, { status: "full" });
  assert.match(full.view.text, /full/u);
  assert.deepEqual(checked(intent(full, back)), managing);
  assert(!actionIds(commit(review, approve, { status: "approved" })).includes("group-pending-2"));
  assert(!actionIds(commit(review, decline, { status: "declined" })).includes("group-pending-2"));

  const withdraw = "withdraw-group-request";
  const form = checked(intent(checked(intent({ state: null }, "add-contacts")), "search-category", "groups"));
  const results = read(form, "contact-query", { status: "available", name: "Group" }, id);
  assert.equal(results.view.navigation.items.at(-1).label, "Group");
  const row = "result-0";
  const waiting = checked(reply(results, "join-group", "committed", { status: "requested", invitation: 2 }, row));
  assert.deepEqual(JSON.parse(intent(waiting, withdraw, row).accountRequest),
    { operation: "group_join_cancel", group: id, invitation: 2 });
  const staleWithdrawal = checked(reply(waiting, withdraw, "rejected", undefined, row));
  assert.equal(staleWithdrawal.view.navigation.entryActions, undefined);
  assert.match(staleWithdrawal.view.localizations.zh.labels["entry.result-0.detail"], /重新搜索/u);
  assert.deepEqual(reply(waiting, withdraw, "read", { status: "cancelled" }, row), rejected);
  const withdrawn = checked(reply(waiting, withdraw, "committed", { status: "cancelled" }, row));
  assert.equal(withdrawn.view.navigation.entryActions[0].id, "join-group");
}
