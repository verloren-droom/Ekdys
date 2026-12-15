// A 576-byte message plus quote metadata fits a 2048-byte request even when
// every permitted character needs JSON escaping.
export const MAX_TEXT_BYTES = 576;
export const MAX_REQUEST_BYTES = 2048;
export const MAX_MESSAGES = 32;
export const MAX_QUERY_BYTES = 96;
export const MESSAGE_PAGE_SIZE = 2;
