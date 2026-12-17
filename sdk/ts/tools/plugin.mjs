#!/usr/bin/env node
import { resolve } from "node:path";
import { parseArgs } from "node:util";
import { buildPlugin } from "./build.mjs";
import { packDirectory } from "./export.mjs";
import { initialize, projectFields } from "./project.mjs";
import { previewOptions, previewPlugin } from "./preview.mjs";

const usage = `Usage
  ekdys-plugin init [--target client|server] [--language ts|js] [--project DIRECTORY]
                    [--name NAME] [--version VERSION] [--author NAME] [--description TEXT] [--repository URL]
  ekdys-plugin pack SOURCE OUTPUT
  ekdys-plugin dev [--target client|server] [--project DIRECTORY]
  ekdys-plugin build [--output DIRECTORY] [--replace] [--project DIRECTORY]

Dev previews client widgets or server administration settings. Save changes to refresh the desktop window.
Build reads package.json and each target’s plugin.json and plugin.ts or plugin.js.
Build writes installable directories, compressed archives and SHA-256 checksums.`;

try {
  const [operation, ...args] = process.argv.slice(2);
  if (operation === undefined || operation === "--help" || (args.length === 1 && args[0] === "--help")) {
    console.log(usage);
  } else if (operation === "pack") {
    if (args.length !== 2) throw new Error(usage);
    console.log(JSON.stringify(await packDirectory(resolve(args[0]), resolve(args[1]))));
  } else if (operation === "dev") {
    const { project, target } = previewOptions(args);
    await previewPlugin(resolve(project ?? "."), { target });
  } else if (operation === "init" || operation === "build") {
    const { values } = parseArgs({
      args,
      options: {
        project: { type: "string" },
        ...(operation === "init"
          ? Object.fromEntries([...projectFields, "target", "language"].map(key => [key, { type: "string" }]))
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
