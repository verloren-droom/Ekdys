/** Declarative server-plugin selection. Rust owns the original identity gate,
 * Host tickets, encrypted Store, exact revision, decoder and cleared output.
 * This module grants no capability and performs no file or network access.
 */
import { readUniqueJson } from "./json.js";
import { ownDataFields, recordId, recordRevision } from "./validation.js";
import type { DataInput } from "./data.js";

export type MediaProfile = "rgba" | "pcm";

export type MediaPreview = {
  mediaVersion: 1;
  record: string;
  revision: string;
  profile: MediaProfile;
};

export type MediaHandler = (input: DataInput) => MediaPreview;

export class MediaValidationError extends Error {
  readonly code = "media_plugin_selection_invalid";

  constructor() {
    super("media_plugin_selection_invalid");
    this.name = "MediaValidationError";
  }
}

function invalid(): never {
  throw new MediaValidationError();
}

function checked(input: unknown): MediaPreview {
  const fields = ownDataFields(input, ["mediaVersion", "record", "revision", "profile"]);
  if (!fields || fields.mediaVersion !== 1 || !recordId(fields.record) ||
      !recordRevision(fields.revision) || (fields.profile !== "rgba" && fields.profile !== "pcm")) invalid();
  return {
    mediaVersion: 1,
    record: fields.record,
    revision: fields.revision,
    profile: fields.profile,
  };
}

/** Select an exact record in the host's attached namespace; never choose latest. */
export function createMediaPreview(record: string, revision: string, profile: MediaProfile): MediaPreview {
  return checked({ mediaVersion: 1, record, revision, profile });
}

/** Text boundaries reject duplicate keys, including escaped aliases. */
export function parseMediaPreview(input: string): MediaPreview {
  try {
    return checked(readUniqueJson(input, 512));
  } catch {
    return invalid();
  }
}
