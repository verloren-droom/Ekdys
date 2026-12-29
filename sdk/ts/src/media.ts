/** Media declarations never open resources or grant playback authority. */
import { readUniqueJson } from "./json.js";
import { ownDataFields, recordId, recordRevision, resourceName } from "./validation.js";
import type { DataInput } from "./data.js";

export type MediaProfile = "rgba" | "pcm";
export type MediaPlayer = { resource: string };

export type MediaPreview = {
  mediaVersion: 1;
  record: string;
  revision: string;
  profile: MediaProfile;
};

export type MediaPreviewOptions = Omit<MediaPreview, "mediaVersion">;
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

export function isPlayerResource(value: unknown): value is string {
  return resourceName(value) && (value.endsWith(".m4a") || value.endsWith(".mp4"));
}

/** Declare a bundled resource. The client starts playback on user input. */
export function createMediaPlayer(resource: string): MediaPlayer {
  if (arguments.length !== 1 || !isPlayerResource(resource)) invalid();
  return { resource };
}

function checked(fields: Record<keyof MediaPreviewOptions, unknown> | undefined): MediaPreview {
  if (!fields || !recordId(fields.record) ||
      !recordRevision(fields.revision) || (fields.profile !== "rgba" && fields.profile !== "pcm")) invalid();
  return {
    mediaVersion: 1,
    record: fields.record,
    revision: fields.revision,
    profile: fields.profile,
  };
}

/** Select an exact record in the host's attached namespace; never choose latest. */
export function createMediaPreview(options: MediaPreviewOptions): MediaPreview {
  return checked(ownDataFields(options, ["record", "revision", "profile"]));
}

/** Text boundaries reject duplicate keys, including escaped aliases. */
export function parseMediaPreview(input: string): MediaPreview {
  try {
    const fields = ownDataFields(readUniqueJson(input, 512), ["mediaVersion", "record", "revision", "profile"]);
    if (fields?.mediaVersion !== 1) invalid();
    return checked(fields);
  } catch {
    return invalid();
  }
}
