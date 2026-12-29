// Build synthetic plugins against the SDK's public bundled declarations.
import { fileURLToPath } from "node:url";
import { compile, bundle } from "../../../sdk/ts/build-tools.mjs";

const root = fileURLToPath(new URL("./", import.meta.url));
const args = process.argv.slice(2);
if (args.length > 1 || (args.length === 1 && args[0] !== "--typecheck")) {
  throw new Error("usage: node tests/fixtures/plugins/build.mjs [--typecheck]");
}

for (const name of ["probe", "widget", "chat", "autoreply", "peer", "peer-async", "media"]) {
  await compile(`${root}${name}-ts/tsconfig.json`, { args: ["--noEmit"] });
  if (args[0] === "--typecheck") continue;
  await bundle({ cwd: fileURLToPath(new URL("../../../sdk/ts/", import.meta.url)), input: `${root}${name}-ts/plugin.ts` }, {
    file: `${root}${name}-ts/plugin.js`, format: "iife", sourcemap: false, comments: { jsdoc: false },
  });
}
