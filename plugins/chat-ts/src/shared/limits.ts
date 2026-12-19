import { MAX_DATA_VALUE_BYTES } from "@ekdys/plugin-sdk";

// A 576-byte message plus quote metadata fits a 2048-byte request even when
// every permitted character needs JSON escaping.
export const MAX_TEXT_BYTES = 576;
export const MAX_REQUEST_BYTES = MAX_DATA_VALUE_BYTES;
export const MAX_REPLY_BYTES = MAX_DATA_VALUE_BYTES;
export const MAX_MESSAGES = 32;
export const MAX_QUERY_BYTES = 96;
export const MESSAGE_PAGE_SIZE = 2;

// Both sides of the chat protocol must agree on page cursors and record sizes.
export const MAX_FRIENDS = 16;
export const FRIEND_PAGE_SIZE = 12;
export const CONTACT_SEARCH_PAGE_SIZE = 5;
export const DIRECTORY_PAGE_SIZE = 8;
export const MAX_GROUP_MEMBERS = 16;
export const MAX_GROUP_NAME_BYTES = 80;
export const GROUP_PENDING_PAGE_SIZE = 8;
