// Build synthetic plugins against the SDK's public bundled declarations.
import { fileURLToPath } from "node:url";
import { compile, bundle } from "../../../sdk/ts/build-tools.mjs";

const root = fileURLToPath(new URL("./", import.meta.url));
const args = process.argv.slice(2);
if (args.length > 1 || (args.length === 1 && args[0] !== "--typecheck")) {
  throw new Error("usage: node tests/fixtures/plugins/build.mjs [--typecheck]");
}

const bundled = ["autoreply", "peer", "peer-async", "media"];
const typecheckOnly = args[0] === "--typecheck";
for (const name of ["probe", "widget", "chat", ...bundled]) {
  const flags = ["--removeComments"];
  if (typecheckOnly || bundled.includes(name)) flags.push("--noEmit");
  compile(`${root}${name}-ts/tsconfig.json`, flags);
}
if (!typecheckOnly) {
  for (const name of bundled) {
    await bundle({ input: `${root}${name}-ts/plugin.ts` }, {
      file: `${root}${name}-ts/plugin.js`,
      format: "iife", sourcemap: false, comments: { jsdoc: false },
    });
  }
}
