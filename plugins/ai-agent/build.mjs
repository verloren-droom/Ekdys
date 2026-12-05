import { createHash } from "node:crypto";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { bundleScript, compile } from "../../sdk/ts/build-tools.mjs";
import { createLanguageTable, languageAlternatives, languageMessages, parseJsonValue, parseManifest } from "../../sdk/ts/dist/ekdys-sdk.js";
import { checkWorkspace } from "./test/workspace.mjs";

const path = name => fileURLToPath(new URL(name, import.meta.url));
const readJson = async name => parseJsonValue(new TextDecoder("utf-8", {fatal: true}).decode(await readFile(path(name))));
const [en, zh, manifest, logo] = await Promise.all([
  readJson("src/client/languages/en.json"),
  readJson("src/client/languages/zh.json"),
  readJson("src/client/plugin.json"),
  readFile(path("assets/logo.png")),
]);
const languages = createLanguageTable("en", { en, zh });
compile(path("tsconfig.json"));
manifest.contributions = [{
  type: "ui.navigation",
  label: languageMessages(languages).title,
  labels: languageAlternatives(languages, messages => messages.title),
}];
manifest.resources = [{name: "logo.png", bytes: logo.length, sha256: createHash("sha256").update(logo).digest("hex")}];
const manifestJson = `${JSON.stringify(manifest, null, 2)}\n`;
parseManifest(manifestJson);
const script = await bundleScript({
  input: path("src/client/plugin.ts"),
  transform: { define: { AI_AGENT_LANGUAGES: JSON.stringify(languages) } },
});
checkWorkspace(script);
await mkdir(path("dist/client"), { recursive: true });
await writeFile(path("dist/client/plugin.js"), script);
await writeFile(path("dist/client/resources.bin"), logo);
await writeFile(path("dist/client/plugin.json"), manifestJson);
