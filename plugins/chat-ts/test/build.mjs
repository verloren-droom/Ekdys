import { readFile } from "node:fs/promises";
import { checkClient, checkPreview } from "./client.mjs";
import { checkAccountDeletion, checkAttachmentDelivery, checkServer } from "./server.mjs";

export async function check({ target, script, languages, manifest, preview }) {
  if (target === "client") {
    checkClient(script);
    checkPreview(await preview());
    return;
  }
  checkServer(script, languages, manifest);
  checkAccountDeletion(script);
  const fixtures = new URL("../../../tests/fixtures/", import.meta.url);
  const clips = await Promise.all(["playback.m4a", "playback.mp4"].map(async name => ({
    name, content: await readFile(new URL(`media/${name}`, fixtures)),
  })));
  const logo = await readFile(new URL("../resources/logo.png", import.meta.url));
  const jpeg = await readFile(new URL("client-ui/swatch.jpg", fixtures));
  checkAttachmentDelivery(script, logo, jpeg, clips);
}
