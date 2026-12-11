#!/usr/bin/env node
import { mkdir, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { parseManifest } from "../dist/ekdys-sdk.js";
import { buildPlugin } from "./build.mjs";

const usage = `Usage
  ekdys-plugin init [--id dev.example.my-plugin] [--target client|server] [--repository https://github.com/OWNER/REPO] [--slug my-plugin] [--project DIRECTORY]
  ekdys-plugin build [--output DIRECTORY] [--project DIRECTORY]

Build reads src/client and src/server, each with plugin.json and plugin.ts or plugin.js.
Default output is dist/SLUG-vVERSION. Copy its release/ files to plugin-SLUG-vVERSION.`;

async function initialize(project, options) {
  const target = options.target ?? "client";
  const slug = options.slug ?? "my-plugin";
  const publisher = "dev.example";
  const id = options.id ?? `${publisher}.${slug}`;
  const manifest = JSON.stringify({
    formatVersion: 1, apiVersion: 1, id, publisher: id.split(".").slice(0, -1).join("."),
    version: "0.1.0", target, entry: "plugin.js",
    repository: `${options.repository ?? `https://github.com/example/${slug}`}#release=${slug}`,
    permissions: [],
  }, null, 2) + "\n";
  parseManifest(manifest);
  const source = join(project, "src", target);
  await mkdir(join(project, "src"), { recursive: true });
  await mkdir(source);
  try {
    await writeFile(join(source, "plugin.json"), manifest, { flag: "wx" });
    await writeFile(join(source, "plugin.ts"), "// Implement the plugin entry point here.\n", { flag: "wx" });
    await mkdir(join(source, "resources"));
    await mkdir(join(source, "languages"));
  } catch (error) {
    await rm(source, { recursive: true, force: true });
    throw error;
  }
  console.log(`Created ${source}. Implement plugin.ts, then run ekdys-plugin build.`);
}

try {
  const [operation, ...args] = process.argv.slice(2);
  if (operation === undefined || operation === "--help" || (args.length === 1 && args[0] === "--help")) {
    console.log(usage);
  } else if (operation === "init" || operation === "build") {
    const { values } = parseArgs({
      args,
      options: {
        project: { type: "string" },
        ...(operation === "init"
          ? { id: { type: "string" }, target: { type: "string" }, repository: { type: "string" }, slug: { type: "string" } }
          : { output: { type: "string" } }),
      },
    });
    const project = resolve(values.project ?? ".");
    if (operation === "init") {
      await initialize(project, values);
    } else {
      await buildPlugin(project, { output: values.output });
    }
  } else {
    throw new Error(`Unknown command: ${operation}\n${usage}`);
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
