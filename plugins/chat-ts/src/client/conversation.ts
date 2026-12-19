import type { WidgetListItem } from "@ekdys/plugin-sdk";
import type { AttachmentFormat } from "../shared/attachments.js";
import type { AttachmentUpload } from "./attachments.js";
import type { GroupPanel } from "./group-details.js";
import type { SearchState } from "./history-search.js";

export type Preferences = { pinned: boolean; muted: boolean };
export type Entry = Preferences & {
  key: string; friendship?: number; name?: string; lastMessageAt?: number;
  lastMessageSequence?: number; lastMessagePreview?: string | null; unreadCount?: number;
};
export type ChatItem = WidgetListItem & { attachmentSlot?: number; senderDeleted?: true; quoteAuthorDeleted?: true };
export type State = {
  entries: Entry[];
  incoming: number;
  unreadBefore?: number;
  nextAfter: string | null;
  selected: string | null;
  nextBefore: number | null;
  nextNewer: number | null;
  messages: ChatItem[];
  formats?: AttachmentFormat[];
  attachmentLimit?: number | null;
  attachmentCount?: number;
  attachmentUpload?: AttachmentUpload;
  search?: SearchState;
  options?: "menu" | "removeFriend";
  groupPanel?: GroupPanel;
  members?: {id: string; name: string}[];
  readThrough?: number;
  syncDirectory?: true;
};

export const conversationAction = "conversation";
export const nextPage = "next-page";
export const older = "older-messages";
export const newer = "newer-messages";
export const latest = "latest-messages";
export const optionsAction = "conversation-options";
export const toggleMute = "toggle-conversation-mute";
export const togglePin = "toggle-conversation-pin";
export const removeFriendAction = "remove-friend";
export const confirmRemoval = "confirm-remove-friend";
export const notifyMessages = "notify-new-messages";
export const send = "send-message";
export const syncConversation = "sync-active-view";

export function sequenceOf(item: WidgetListItem): number {
  return Number(item.id.slice(1));
}

export function itemId(value: string) {
  const separator = value.indexOf(":");
  const prefix = value.slice(0, 1);
  return prefix + BigInt("0x" + value.slice(separator + 1)).toString(36);
}
