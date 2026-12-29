#!/usr/bin/env node
import { resolve } from "node:path";
import { parseArgs } from "node:util";
import { packSize } from "./resources.mjs";
import { formatError } from "./errors.mjs";
import { buildPlugin, checkPlugin } from "./build.mjs";
import { packDirectory } from "./export.mjs";
import { initialize, projectFields, targetOptions } from "./project.mjs";
import { previewPlugin } from "./preview.mjs";

Error.stackTraceLimit = Infinity;

const usage = `Usage
  ekdys-plugin init [--target client|server] [--language ts|js] [--project DIRECTORY]
                    [--name NAME] [--version VERSION] [--author NAME] [--description TEXT] [--repository URL]
  ekdys-plugin pack SOURCE OUTPUT [--pack-size-mib SIZE]
  ekdys-plugin check [--target client|server] [--project DIRECTORY]
  ekdys-plugin dev [--target client|server] [--project DIRECTORY]
  ekdys-plugin build [--pack-size-mib SIZE] [--output DIRECTORY] [--replace] [--project DIRECTORY]

Check validates sources and resources without executing the plugin or exporting files.
Dev previews client widgets or server administration settings. Save changes to refresh the desktop window.
Build reads package.json and each target’s plugin.json and plugin.ts or plugin.js.
Build writes installable directories, compressed archives and SHA-256 checksums.`;

try {
  const [operation, ...args] = process.argv.slice(2);
  if (operation === undefined || operation === "--help" || (args.length === 1 && args[0] === "--help")) {
    console.log(usage);
  } else if (operation === "pack") {
    const { values, positionals } = parseArgs({
      args, allowPositionals: true, options: { "pack-size-mib": { type: "string" } },
    });
    if (positionals.length !== 2) throw new Error(usage);
    console.log(JSON.stringify(await packDirectory(resolve(positionals[0]), resolve(positionals[1]), packSize(values["pack-size-mib"]))));
  } else if (operation === "check" || operation === "dev") {
    const { project, target } = targetOptions(args);
    const run = operation === "check" ? checkPlugin : previewPlugin;
    await run(resolve(project ?? "."), { target });
  } else if (operation === "init" || operation === "build") {
    const { values } = parseArgs({
      args,
      options: {
        project: { type: "string" },
        ...(operation === "init"
          ? Object.fromEntries([...projectFields, "target", "language"].map(key => [key, { type: "string" }]))
          : { output: { type: "string" }, replace: { type: "boolean" }, "pack-size-mib": { type: "string" } }),
      },
    });
    const project = resolve(values.project ?? ".");
    if (operation === "init") {
      await initialize(project, values);
    } else {
      await buildPlugin(project, { output: values.output, replace: values.replace, packBytes: packSize(values["pack-size-mib"]) });
    }
  } else {
    throw new Error(`Unknown command: ${operation}\n${usage}`);
  }
} catch (error) {
  console.error(formatError(error));
  process.exitCode = 1;
}
