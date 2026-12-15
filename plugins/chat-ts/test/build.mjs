import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { compileTarget, readTarget } from "../../../sdk/ts/tools/build.mjs";
import { checkClient, checkPreview } from "./client.mjs";
import { checkAccountDeletion, checkAttachmentDelivery, checkServer } from "./server.mjs";

export async function check({ target, script, languages, manifest }) {
  if (target === "client") {
    checkClient(script);
    const project = fileURLToPath(new URL("../", import.meta.url));
    const files = await readTarget(project, target);
    checkPreview(await compileTarget(project, files, { preview: true }));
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
