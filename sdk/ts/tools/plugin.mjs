#!/usr/bin/env node
import { randomUUID } from "node:crypto";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { parseManifest } from "../dist/ekdys-sdk.js";
import { buildPlugin } from "./build.mjs";
import { previewOptions, previewPlugin } from "./preview.mjs";

const usage = `Usage
  ekdys-plugin init [--target client|server] [--language ts|js] [--id ID] [--repository URL] [--slug SLUG] [--project DIRECTORY]
  ekdys-plugin dev [--target client|server] [--project DIRECTORY]
  ekdys-plugin build [--output DIRECTORY] [--replace] [--project DIRECTORY]

Dev previews client widgets or server administration settings. Save changes to refresh the desktop window.
Build reads src/client and src/server, each with plugin.json and plugin.ts or plugin.js.
A GitHub release selector in the manifest enables Release attachments.`;

async function addDevCommand(project) {
  const path = join(project, "package.json");
  const source = await readFile(path, "utf8").catch(error => {
    if (error.code !== "ENOENT") throw error;
    return "{}";
  });
  const manifest = JSON.parse(source);
  manifest.scripts ??= {};
  if (Object.hasOwn(manifest.scripts, "dev")) return "npx --no-install ekdys-plugin dev";
  manifest.scripts.dev = "ekdys-plugin dev";
  const temporary = join(project, `.package-${randomUUID()}.json`);
  try {
    await writeFile(temporary, JSON.stringify(manifest, null, 2) + "\n", { flag: "wx" });
    await rename(temporary, path);
  } finally {
    await rm(temporary, { force: true });
  }
  return "npm run dev";
}

async function initialize(project, options) {
  const target = options.target ?? "client";
  const slug = options.slug ?? "my-plugin";
  const language = options.language ?? "ts";
  if (language !== "ts" && language !== "js") throw new Error("Choose --language ts or js.");
  if (options.repository && !options.repository.startsWith("https://github.com/")) {
    throw new Error("Choose a GitHub repository URL.");
  }
  const publisher = "dev.example";
  const id = options.id ?? `${publisher}.${slug}`;
  const manifest = JSON.stringify({
    formatVersion: 1, apiVersion: 1, id, publisher: id.split(".").slice(0, -1).join("."),
    version: "0.1.0", target, entry: "plugin.js",
    ...(options.repository && { repository: `${options.repository}#release=${slug}` }),
    permissions: [],
    ...(target === "client" && { contributions: [{ type: "ui.navigation", label: slug }] }),
  }, null, 2) + "\n";
  parseManifest(manifest);
  const source = join(project, "src", target);
  await mkdir(join(project, "src"), { recursive: true });
  await mkdir(source);
  try {
    await writeFile(join(source, "plugin.json"), manifest, { flag: "wx" });
    await writeFile(join(source, `plugin.${language}`), "", { flag: "wx" });
    await mkdir(join(source, "resources"));
    await mkdir(join(source, "languages"));
    const command = await addDevCommand(project);
    const next = target === "client" ? command : "ekdys-plugin build";
    console.log(`Created ${source}. Implement plugin.${language}, then run ${next}.`);
  } catch (error) {
    await rm(source, { recursive: true, force: true });
    throw error;
  }
}

try {
  const [operation, ...args] = process.argv.slice(2);
  if (operation === undefined || operation === "--help" || (args.length === 1 && args[0] === "--help")) {
    console.log(usage);
  } else if (operation === "dev") {
    const { project, target } = previewOptions(args);
    await previewPlugin(resolve(project ?? "."), { target });
  } else if (operation === "init" || operation === "build") {
    const { values } = parseArgs({
      args,
      options: {
        project: { type: "string" },
        ...(operation === "init"
          ? { id: { type: "string" }, target: { type: "string" }, language: { type: "string" },
              repository: { type: "string" }, slug: { type: "string" } }
          : { output: { type: "string" }, replace: { type: "boolean" } }),
      },
    });
    const project = resolve(values.project ?? ".");
    if (operation === "init") {
      await initialize(project, values);
    } else {
      await buildPlugin(project, { output: values.output, replace: values.replace });
    }
  } else {
    throw new Error(`Unknown command: ${operation}\n${usage}`);
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
