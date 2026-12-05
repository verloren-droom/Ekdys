import { createMediaPreview, type AppInput, type AppOutput, type DataInput, type MediaHandler, type MediaPreview } from "../../../../sdk/ts/dist/ekdys-sdk.js";

const select: MediaHandler = (input: DataInput) => {
  const value: { revision: string; profile: "rgba" | "pcm" } = JSON.parse(input.request.value);
  return createMediaPreview("media:synthetic", value.revision, value.profile);
};
(globalThis as unknown as { handle: (input: AppInput | DataInput) => AppOutput | MediaPreview }).handle = input => {
  if ("dataVersion" in input) return select(input);
  return { eventVersion: 1, state: null,
    view: { inputBinding: "view", text: "Synthetic bounded media selector",
      input: { id: "preview", label: "Select synthetic media", maxBytes: 512 }, items: [] }, events: [] };
};
