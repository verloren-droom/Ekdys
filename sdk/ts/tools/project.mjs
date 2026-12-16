import { randomUUID } from "node:crypto";
import { mkdir, rename, rm, writeFile } from "node:fs/promises";
import { basename, join } from "node:path";
import { API_VERSION, MANIFEST_VERSION, parseManifest } from "../dist/ekdys-sdk.js";
import { fileInfo, jsonBytes, readJson } from "./files.mjs";

export const projectFields = ["name", "version", "description", "publisher", "repository"];
const scripts = { dev: "ekdys-plugin dev", build: "ekdys-plugin build --replace" };

function repositoryUrl(repository, slug) {
  if (repository === undefined) return;
  const url = typeof repository === "string" ? repository : repository?.url;
  if (typeof url !== "string") throw new Error("Set an HTTPS repository URL in package.json.");
  const location = url.replace(/^git\+(?=https:)/u, "").replace(/\.git(?=#|$)/u, "");
  const github = location.startsWith("https://github.com/");
  return github && !location.includes("#") ? `${location}#release=${slug}` : location;
}

function projectMetadata({ name, version, description, publisher, repository }) {
  if (typeof name !== "string") throw new Error("Set a reverse-domain name in package.json.");
  const parts = name.split(".");
  const slug = parts.pop();
  return {
    id: name, version,
    publisher: publisher ?? parts.join("."), description: description === "" ? undefined : description,
    repository: repositoryUrl(repository, slug),
  };
}

export async function readProject(project) {
  return projectMetadata(await readJson(join(project, "package.json")));
}

export function targetManifest(metadata, target, settings) {
  for (const field of Object.keys(settings)) {
    if (!["formatVersion", "apiVersion", "permissions", "dependencies", "contributions"].includes(field)) {
      throw new Error(`src/${target}/plugin.json: unknown field ${field}`);
    }
  }
  return { ...metadata, target, entry: "plugin.js", ...settings };
}

export async function initialize(project, options) {
  const target = options.target ?? "client";
  const language = options.language ?? "ts";
  if (language !== "ts" && language !== "js") throw new Error("Choose --language ts or js.");
  const path = join(project, "package.json");
  const metadata = await fileInfo(path) ? await readJson(path) : { private: true };
  const source = join(project, "src", target);
  const other = target === "client" ? "server" : "client";
  const changes = projectFields.filter(key => options[key] !== undefined && options[key] !== metadata[key]);
  if (changes.length && await fileInfo(join(project, "src", other, "plugin.json"))) {
    throw new Error("Edit shared fields in package.json before adding another target.");
  }
  for (const key of changes) metadata[key] = options[key];
  const shortName = /^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/u;
  const npmName = options.name === undefined && typeof metadata.name === "string" && shortName.test(metadata.name);
  if (metadata.name === undefined || npmName) {
    const folder = basename(project).toLowerCase();
    const slug = metadata.name ?? (shortName.test(folder) ? folder : "my-plugin");
    metadata.name = `${metadata.publisher ?? "dev.example"}.${slug}`;
  }
  metadata.version ??= "0.1.0";
  if (metadata.description === undefined) metadata.description = "";
  metadata.scripts ??= {};
  for (const [key, command] of Object.entries(scripts)) metadata.scripts[key] ??= command;
  const identity = projectMetadata(metadata);
  const settings = { formatVersion: MANIFEST_VERSION, apiVersion: API_VERSION, permissions: [] };
  if (target === "client") {
    settings.contributions = [{ type: "ui.navigation", label: identity.id.split(".").at(-1) }];
  }
  parseManifest(JSON.stringify(targetManifest(identity, target, settings)));
  const temporary = join(project, `.package-${randomUUID()}.json`);
  await mkdir(join(project, "src"), { recursive: true });
  await mkdir(source);
  try {
    await writeFile(join(source, "plugin.json"), jsonBytes(settings), { flag: "wx" });
    await writeFile(join(source, `plugin.${language}`), "", { flag: "wx" });
    await mkdir(join(source, "resources"));
    await mkdir(join(source, "languages"));
    await writeFile(temporary, jsonBytes(metadata), { flag: "wx" });
    await rename(temporary, path);
  } catch (error) {
    await rm(source, { recursive: true, force: true });
    await rm(temporary, { force: true });
    throw error;
  }
  const command = target === "client" ? "dev" : "build";
  const next = metadata.scripts[command] === scripts[command]
    ? `npm run ${command}` : `npx --no-install ${scripts[command]}`;
  console.log(`Created ${source}. Implement plugin.${language}, then run ${next}.`);
}
