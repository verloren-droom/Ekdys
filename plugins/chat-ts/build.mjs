import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { bundleScript, compile } from "../../sdk/ts/build-tools.mjs";
import { createLanguageTable, languageAlternatives, languageMessages, parseJsonValue, parseManifest } from "../../sdk/ts/dist/ekdys-sdk.js";
import { checkClient } from "./test/client.mjs";
import { checkAccountDeletion, checkAttachmentDelivery, checkServer } from "./test/server.mjs";

async function readJson(path) {
  const source = await readFile(new URL(path, import.meta.url));
  return parseJsonValue(new TextDecoder("utf-8", { fatal: true }).decode(source));
}

async function loadLanguages(role) {
  const index = await readJson(`src/${role}/languages/index.json`);
  assert.deepEqual(Object.keys(index).sort(), ["fallback", "languages"]);
  const { fallback, languages } = index;
  assert(Array.isArray(languages) && languages.includes(fallback) &&
    languages.length <= 5 && new Set(languages).size === languages.length &&
    languages.every(language => typeof language === "string" && /^[a-z]{2,3}$/u.test(language)),
    "Invalid chat language index");

  const catalogs = Object.create(null);
  for (const language of languages) {
    const catalog = await readJson(`src/${role}/languages/${language}.json`);
    assert.deepEqual(Object.keys(catalog).sort(), ["locale", "messages"]);
    assert.equal(catalog.locale, language);
    catalogs[language] = catalog.messages;
  }
  return createLanguageTable(fallback, catalogs);
}

compile(fileURLToPath(new URL("tsconfig.json", import.meta.url)));
const chatLanguages = await loadLanguages("client");
const clientManifest = await readJson("src/client/plugin.json");
clientManifest.contributions.unshift({
  type: "ui.navigation",
  badgeOrder: ["mismatch", "count", "update"],
  label: languageMessages(chatLanguages).title,
  labels: languageAlternatives(chatLanguages, messages => messages.title),
});
const logo = await readFile(new URL("assets/logo.png", import.meta.url));
const logoResource = { name: "logo.png", bytes: logo.length, sha256: createHash("sha256").update(logo).digest("hex") };
const packages = [];
for (const [role, entry] of [["client", "plugin.ts"], ["server", "server.ts"]]) {
  const source = new URL(`src/${role}/`, import.meta.url);
  const output = new URL(`dist/${role}/`, import.meta.url);
  const languages = role === "client" ? chatLanguages : await loadLanguages(role);
  const script = await bundleScript({
    input: fileURLToPath(new URL(entry, source)),
    transform: { define: { CHAT_LANGUAGES: JSON.stringify(languages) } },
  });
  const manifest = role === "client" ? clientManifest : await readJson("src/server/plugin.json");
  manifest.resources = [logoResource];
  const manifestJson = `${JSON.stringify(manifest, null, 2)}\n`;
  const parsed = parseManifest(manifestJson);
  if (role === "client") {
    checkClient(script);
  } else {
    checkServer(script, languages, parsed);
    checkAccountDeletion(script);
    const fixtures = new URL("../../tests/fixtures/media/", import.meta.url);
    const clips = await Promise.all(["playback.m4a", "playback.mp4"].map(async name => ({
      name, content: await readFile(new URL(name, fixtures)),
    })));
    const jpeg = await readFile(new URL("../../tests/fixtures/client-ui/swatch.jpg", import.meta.url));
    checkAttachmentDelivery(script, logo, jpeg, clips);
  }
  packages.push({ output, script, manifestJson });
}
for (const { output, script, manifestJson } of packages) {
  await mkdir(output, { recursive: true });
  await writeFile(new URL("plugin.js", output), script);
  await writeFile(new URL("resources.bin", output), logo);
  await writeFile(new URL("plugin.json", output), manifestJson);
}
