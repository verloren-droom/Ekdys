import { MAX_FRIENDS, FRIEND_PAGE_SIZE, CONTACT_SEARCH_PAGE_SIZE } from "../shared/limits.js";
import { FirstPage } from "./page.js";
import { parseJsonValue, type DataInput } from "@ekdys/plugin-sdk";
import { account, cursor, exact, identifier, invalid, object, pair, positiveSequence, reply, select, type Fields } from "./records.js";

export const FRIENDS_RECORD = "friends";
const MAX_PAIRS = 64;
const MAX_OUTGOING = 8;

type Friendship = { first: string; second: string; requestedBy: string | null; invitation: number };
type Directory = { latestInvitation: number; pairs: Friendship[] };
type FriendshipStatus = "friend" | "incoming" | "outgoing";
type Command =
  | { operation: "friend_list"; after: string | null; filter: FriendshipStatus | undefined; query?: string }
  | { operation: "friend_request_count" }
  | { operation: "friend_status"; peer: string }
  | { operation: "friend_request"; peer: string }
  | { operation: "friend_remove"; peer: string; friendship: number }
  | { operation: "friend_accept" | "friend_decline" | "friend_cancel"; peer: string; invitation: number };

function command(fields: Fields): Command {
  const { operation } = fields;
  if (operation === "friend_request_count") {
    if (!exact(fields, "operation")) invalid();
    return { operation };
  }
  if (operation === "friend_list") {
    const filter = fields.status;
    const query = fields.query;
    if (!exact(fields, "operation", "after", ...(filter === undefined ? [] : ["status"]),
        ...(query === undefined ? [] : ["query"])) ||
        (query !== undefined && (typeof query !== "string" || !/^[a-f0-9]{1,32}$/u.test(query))) ||
        (filter !== undefined && filter !== "friend" && filter !== "incoming" && filter !== "outgoing")) invalid();
    return {
      operation,
      after: fields.after === null ? null : account(fields.after, "user:"),
      filter,
      ...(query === undefined ? {} : {query}),
    };
  }

  const peer = account(fields.peer, "user:");
  switch (operation) {
    case "friend_status":
    case "friend_request":
      if (exact(fields, "operation", "peer")) return { operation, peer };
      break;
    case "friend_remove":
      if (exact(fields, "operation", "peer", "friendship") && positiveSequence(fields.friendship)) {
        return { operation, peer, friendship: fields.friendship };
      }
      break;
    case "friend_accept":
    case "friend_decline":
    case "friend_cancel":
      if (exact(fields, "operation", "peer", "invitation") && positiveSequence(fields.invitation)) {
        return { operation, peer, invitation: fields.invitation };
      }
      break;
  }
  return invalid();
}

function directory(value: string | null): Directory {
  if (value === null) return { latestInvitation: 0, pairs: [] };
  const state = object(parseJsonValue(value));
  const { latestInvitation, pairs } = state;
  if (!exact(state, "latestInvitation", "pairs") || !cursor(latestInvitation) ||
      !Array.isArray(pairs) || pairs.length > MAX_PAIRS) invalid();
  const accounts = new Set<string>();
  const invitations = new Set<number>();
  return {
    latestInvitation,
    pairs: pairs.map(raw => {
      const edge = object(raw);
      const { first, second, requestedBy, invitation: sequence } = edge;
      if (!exact(edge, "first", "second", "requestedBy", "invitation") ||
          !identifier(first) || !identifier(second) || first >= second ||
          (requestedBy !== null && requestedBy !== first && requestedBy !== second) ||
          !positiveSequence(sequence, latestInvitation) || invitations.has(sequence)) invalid();
      const key = first + second;
      if (accounts.has(key)) invalid();
      accounts.add(key);
      invitations.add(sequence);
      return { first, second, requestedBy, invitation: sequence };
    }),
  };
}

export function eraseFriendships(value: string, target: string): Directory | undefined {
  const state = directory(value);
  const pairs = state.pairs.filter(edge => edge.first !== target && edge.second !== target);
  return pairs.length === state.pairs.length ? undefined : { ...state, pairs };
}

function peerOf(edge: Friendship, caller: string): string | null {
  return edge.first === caller ? edge.second : edge.second === caller ? edge.first : null;
}

function status(edge: Friendship | undefined, caller: string) {
  if (edge === undefined) return { status: "none" };
  if (edge.requestedBy === null) return { status: "friend", friendship: edge.invitation };
  return { status: edge.requestedBy === caller ? "outgoing" : "incoming", invitation: edge.invitation };
}

function list(state: Directory, caller: string, { after, filter, query }: Extract<Command, { operation: "friend_list" }>) {
  const page = new FirstPage<string, Friendship>(query === undefined ? FRIEND_PAGE_SIZE : CONTACT_SEARCH_PAGE_SIZE);
  for (const edge of state.pairs) {
    const peer = peerOf(edge, caller);
    if (peer === null || (after !== null && peer <= after) || (query !== undefined && !peer.includes(query))) continue;
    if (filter !== undefined && status(edge, caller).status !== filter) continue;
    page.add(peer, edge);
  }
  const { entries, nextAfter } = page.project((peer, edge) => ({ peer: "user:" + peer, ...status(edge, caller) }));
  return reply({ entries, nextAfter: nextAfter === null ? null : "user:" + nextAfter });
}

function friendsFull(state: Directory, first: string, second: string) {
  let left = 0, right = 0;
  for (const edge of state.pairs) {
    if (edge.requestedBy !== null) continue;
    if (peerOf(edge, first) !== null && ++left >= MAX_FRIENDS) return true;
    if (peerOf(edge, second) !== null && ++right >= MAX_FRIENDS) return true;
  }
  return false;
}

export function areFriends(record: string | null, caller: string, peers: readonly string[]): boolean {
  const { pairs } = directory(record);
  if (peers.length === 1) return pairs.some(edge => edge.requestedBy === null && peerOf(edge, caller) === peers[0]);
  const remaining = new Set(peers);
  for (const edge of pairs) {
    if (edge.requestedBy !== null) continue;
    const peer = peerOf(edge, caller);
    if (peer !== null && remaining.delete(peer) && !remaining.size) return true;
  }
  return remaining.size === 0;
}

function collectFriends(state: Directory, caller: string, peers?: Map<string, number>) {
  let incoming = 0;
  for (const edge of state.pairs) {
    const peer = peerOf(edge, caller);
    if (peer === null) continue;
    if (edge.requestedBy === null) peers?.set(peer, edge.invitation);
    else if (edge.requestedBy === peer) incoming++;
  }
  return incoming;
}

export function friendshipDirectory(record: string | null, caller: string) {
  const peers = new Map<string, number>();
  const incoming = collectFriends(directory(record), caller, peers);
  return { peers, incoming };
}

export function friends(fields: Fields, caller: string, record: DataInput["record"]) {
  const request = command(fields);
  if ("peer" in request && request.peer === caller) invalid();
  if (record === undefined) return select(FRIENDS_RECORD);
  const state = directory(record.value);
  if (request.operation === "friend_list") return list(state, caller, request);
  if (request.operation === "friend_request_count") return reply({ incoming: collectFriends(state, caller) });

  const [first, second] = pair(caller, request.peer);
  const index = state.pairs.findIndex(edge => edge.first === first && edge.second === second);
  const edge = state.pairs[index];
  if (request.operation === "friend_status") return reply(status(edge, caller));

  if (request.operation === "friend_request") {
    if (edge !== undefined) return reply(status(edge, caller));
    let outgoing = 0;
    for (const other of state.pairs) {
      if (other.requestedBy === caller && ++outgoing >= MAX_OUTGOING) return reply({ status: "full" });
    }
    if (state.pairs.length === MAX_PAIRS || state.latestInvitation === Number.MAX_SAFE_INTEGER) return reply({ status: "full" });
    const pending = { first, second, requestedBy: caller, invitation: ++state.latestInvitation };
    state.pairs.push(pending);
    return reply(status(pending, caller), state);
  }

  if (edge === undefined) invalid();
  if (request.operation === "friend_remove") {
    if (edge.requestedBy !== null || edge.invitation !== request.friendship) invalid();
  } else {
    if (edge.requestedBy === null || edge.invitation !== request.invitation ||
        (edge.requestedBy === caller) !== (request.operation === "friend_cancel")) invalid();
    if (request.operation === "friend_accept") {
      if (friendsFull(state, first, second)) {
        return reply({ status: "full" });
      }
      edge.requestedBy = null;
      return reply(status(edge, caller), state);
    }
  }
  state.pairs.splice(index, 1);
  return reply({ status: "none" }, state);
}
