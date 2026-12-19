import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { appendFile, cp, mkdir, mkdtemp, readFile, readdir, rm, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const run = promisify(execFile);
const root = fileURLToPath(new URL("../", import.meta.url));

test("consumer builds share valid outputs and preserve them on compile failure", async t => {
  // Keep the same two-level path to the workspace lockfile and installed tools.
  const cache = join(root, "../../.cache");
  await mkdir(cache, { recursive: true });
  const cwd = await mkdtemp(join(cache, "sdk rebuild "));
  t.after(() => rm(cwd, { recursive: true, force: true }));
  for (const name of ["src", "tools", "build.mjs", "build-tools.mjs", "tsconfig.json", "package.json"]) {
    await cp(join(root, name), join(cwd, name), { recursive: true });
  }
  const build = () => run(process.execPath, [
    "--input-type=module", "-e", 'import { ensureSdk } from "./build-tools.mjs"; await ensureSdk()',
  ], { cwd });
  const output = join(cwd, "dist/ekdys-sdk.js");
  const declarations = join(cwd, "dist/ekdys-sdk.d.ts");
  const source = join(cwd, "src/index.ts");
  await Promise.all([build(), build()]);
  const baseline = await readFile(output, "utf8");
  const stamp = await stat(output);
  await build();
  assert.equal((await stat(output)).mtimeMs, stamp.mtimeMs);
  await writeFile(output, "incomplete");
  await build();
  assert.equal(await readFile(output, "utf8"), baseline);
  await appendFile(source, "\nexport const fixtureChanged = 1;\n");
  await build();
  const changed = await readFile(output, "utf8");
  assert.match(changed, /fixtureChanged/);
  assert.match(await readFile(declarations, "utf8"), /fixtureChanged/);
  await appendFile(source, "\nexport const invalid = ;\n");
  await assert.rejects(build(), /TypeScript failed/);
  assert.equal(await readFile(output, "utf8"), changed);
  assert.deepEqual(await readdir(join(cwd, ".build")), ["sdk.sha256"]);
});
