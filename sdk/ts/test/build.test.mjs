import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { API_VERSION, MANIFEST_VERSION } from "../dist/ekdys-sdk.js";

const tool = fileURLToPath(new URL("../dist/ekdys-plugin.mjs", import.meta.url));

test("the bundled CLI initializes, builds and packs an npm project without external commands", async t => {
  const cwd = await mkdtemp(join(tmpdir(), "Ekdys 插件 "));
  t.after(() => rm(cwd, { recursive: true, force: true }));
  const env = { ...process.env, PATH: cwd };
  const run = (...args) => execFileSync(process.execPath, [tool, ...args], { cwd, env, encoding: "utf8", stdio: "pipe" });
  const metadata = {
    name: "notes", version: "1.2.0", description: "", scripts: { dev: "my-preview" },
    repository: { type: "git", url: "git+https://code.example.org/team/notes.git" },
  };
  const path = join(cwd, "package.json");
  await writeFile(path, JSON.stringify(metadata));
  run("init", "--publisher", "org.team");
  const project = JSON.parse(await readFile(path));
  assert.equal(project.name, "org.team.notes");
  assert.equal(project.scripts.dev, metadata.scripts.dev);
  assert.equal(project.scripts.build, "ekdys-plugin build --replace");

  await writeFile(join(cwd, "src/client/plugin.ts"), "globalThis.handle = (): string => 'hello';");
  run("build");
  const target = join(cwd, "dist/org.team.notes-v1.2.0/client");
  const manifest = JSON.parse(await readFile(join(target, "plugin.json")));
  const source = join(cwd, "src/client/plugin.json");
  const settings = JSON.parse(await readFile(source));
  assert.equal(settings.formatVersion, MANIFEST_VERSION);
  assert.equal(settings.apiVersion, API_VERSION);
  assert.equal(manifest.formatVersion, settings.formatVersion);
  assert.equal(manifest.apiVersion, settings.apiVersion);
  assert.equal(manifest.id, project.name);
  assert.equal(manifest.publisher, "org.team");
  assert.equal(manifest.repository, "https://code.example.org/team/notes");
  assert.equal(Object.hasOwn(manifest, "description"), false);
  const receipt = JSON.parse(run("pack", target, "first"));
  run("build", "--replace");
  assert.deepEqual(JSON.parse(run("pack", target, "second")), receipt);
  assert.deepEqual(await readFile(join(cwd, "first/ekdys-plugin.tar.gz")),
    await readFile(join(cwd, "second/ekdys-plugin.tar.gz")));

  for (const key of ["formatVersion", "apiVersion"]) {
    for (const value of [undefined, settings[key] + 1]) {
      await writeFile(source, JSON.stringify({ ...settings, [key]: value }));
      assert.throws(() => run("build", "--replace"), error => error.stderr.includes(key));
    }
  }
  assert.deepEqual(JSON.parse(await readFile(join(target, "plugin.json"))), manifest);
});
