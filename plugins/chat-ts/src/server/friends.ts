import { parseJsonValue, type DataInput } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { account, cursor, exact, identifier, invalid, object, pair, positiveSequence, reply, select, type Fields } from "./records.js";

export const FRIENDS_RECORD = "friends";
const MAX_PAIRS = 64;
const MAX_FRIENDS = 16;
const MAX_OUTGOING = 8;
const PAGE_SIZE = 12;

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

function incomingCount(state: Directory, caller: string) {
  let incoming = 0;
  for (const edge of state.pairs) {
    if (edge.requestedBy !== null && peerOf(edge, edge.requestedBy) === caller) incoming++;
  }
  return incoming;
}

function list(state: Directory, caller: string, { after, filter, query }: Extract<Command, { operation: "friend_list" }>) {
  const visible = state.pairs.flatMap(edge => {
    const peer = peerOf(edge, caller);
    if (peer === null || (after !== null && peer <= after) || (query !== undefined && !peer.includes(query))) return [];
    const relation = status(edge, caller);
    return filter === undefined || relation.status === filter
      ? [{ peer: `user:${peer}`, ...relation }]
      : [];
  });
  visible.sort((left, right) => left.peer < right.peer ? -1 : left.peer > right.peer ? 1 : 0);
  const entries = visible.slice(0, query === undefined ? PAGE_SIZE : 5);
  return reply({ entries, nextAfter: visible.length > entries.length ? entries.at(-1)?.peer ?? null : null });
}

function acceptedCount(state: Directory, id: string) {
  return state.pairs.filter(edge => edge.requestedBy === null && (edge.first === id || edge.second === id)).length;
}

export function areFriends(record: string | null, caller: string, peers: readonly string[]): boolean {
  const { pairs } = directory(record);
  return peers.every(peer => pairs.some(edge => edge.requestedBy === null &&
    ((edge.first === caller && edge.second === peer) || (edge.second === caller && edge.first === peer))));
}

export function friendshipDirectory(record: string | null, caller: string) {
  const state = directory(record);
  const peers = new Map<string, number>();
  for (const edge of state.pairs) {
    if (edge.requestedBy !== null) continue;
    const peer = peerOf(edge, caller);
    if (peer !== null) peers.set(peer, edge.invitation);
  }
  return { peers, incoming: incomingCount(state, caller) };
}

export function friends(fields: Fields, caller: string, record: DataInput["record"]) {
  const request = command(fields);
  if ("peer" in request && request.peer === caller) invalid();
  if (record === undefined) return select(FRIENDS_RECORD);
  const state = directory(record.value);
  if (request.operation === "friend_list") return list(state, caller, request);
  if (request.operation === "friend_request_count") return reply({ incoming: incomingCount(state, caller) });

  const [first, second] = pair(caller, request.peer);
  const index = state.pairs.findIndex(edge => edge.first === first && edge.second === second);
  const edge = state.pairs[index];
  if (request.operation === "friend_status") return reply(status(edge, caller));

  if (request.operation === "friend_request") {
    if (edge !== undefined) return reply(status(edge, caller));
    const outgoing = state.pairs.filter(other => other.requestedBy === caller).length;
    if (state.pairs.length === MAX_PAIRS || outgoing >= MAX_OUTGOING ||
        state.latestInvitation === Number.MAX_SAFE_INTEGER) return reply({ status: "full" });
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
      if (acceptedCount(state, first) >= MAX_FRIENDS || acceptedCount(state, second) >= MAX_FRIENDS) {
        return reply({ status: "full" });
      }
      edge.requestedBy = null;
      return reply(status(edge, caller), state);
    }
  }
  state.pairs.splice(index, 1);
  return reply({ status: "none" }, state);
}
