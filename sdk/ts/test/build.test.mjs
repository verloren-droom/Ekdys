import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readFile, readdir, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import { gunzipSync } from "node:zlib";
import { API_VERSION, MANIFEST_VERSION } from "../dist/ekdys-sdk.js";

const tool = fileURLToPath(new URL("../dist/ekdys-plugin.mjs", import.meta.url));

test("the bundled CLI initializes, builds and packs an npm project without external commands", async t => {
  const cwd = await mkdtemp(join(tmpdir(), "Ekdys 插件 "));
  t.after(() => rm(cwd, { recursive: true, force: true }));
  const env = { ...process.env, PATH: cwd };
  const run = (...args) => execFileSync(process.execPath, [tool, ...args], { cwd, env, encoding: "utf8", stdio: "pipe" });
  const metadata = {
    name: "notes", version: "1.2.0", description: "", main: "index.js",
    author: "示例团队 <team@example.org> (https://example.org)", scripts: { dev: "my-preview" },
    repository: { type: "git", url: "git+https://code.example.org/team/notes.git" },
  };
  const path = join(cwd, "package.json");
  await writeFile(path, JSON.stringify(metadata));
  run("init");
  const project = JSON.parse(await readFile(path));
  assert.equal(project.name, "dev.example.notes");
  assert.equal(project.type, "module");
  assert.equal(project.main, metadata.main);
  assert.equal(project.scripts.dev, metadata.scripts.dev);
  assert.equal(project.scripts.build, "ekdys-plugin build --replace");

  await writeFile(join(cwd, "src/client/plugin.ts"), "globalThis.handle = (): string => 'hello';");
  run("build");
  const target = join(cwd, "dist/dev.example.notes-v1.2.0/client");
  const manifest = JSON.parse(await readFile(join(target, "plugin.json")));
  const source = join(cwd, "src/client/plugin.json");
  const settings = JSON.parse(await readFile(source));
  assert.equal(settings.formatVersion, MANIFEST_VERSION);
  assert.equal(settings.apiVersion, API_VERSION);
  assert.equal(manifest.formatVersion, settings.formatVersion);
  assert.equal(manifest.apiVersion, settings.apiVersion);
  assert.equal(manifest.name, project.name);
  assert.deepEqual(manifest, {
    ...settings, name: project.name, version: project.version, target: "client", main: "plugin.js",
    author: "示例团队", repository: "https://code.example.org/team/notes",
  });
  const release = join(target, "../release");
  const asset = "dev.example.notes-client-v1.2.0.tar.gz";
  assert.deepEqual((await readdir(release)).sort(), ["checksums.json", asset]);
  const receipt = JSON.parse(run("pack", target, "first"));
  assert.deepEqual(JSON.parse(await readFile(join(release, "checksums.json"))), {
    plugin: project.name, version: project.version,
    packages: [{ target: "client", asset, packageSha256: receipt.sha256, archiveSha256: receipt.archiveSha256 }],
  });
  const archive = await readFile(join(release, asset));
  assert.equal(archive[9], 255, "gzip must not identify the build host");
  assert.deepEqual(archive, await readFile(join(cwd, "first/ekdys-plugin.tar.gz")));
  run("build", "--replace");
  assert.deepEqual(JSON.parse(run("pack", target, "second")), receipt);
  assert.deepEqual(await readFile(join(cwd, "first/ekdys-plugin.tar.gz")),
    await readFile(join(cwd, "second/ekdys-plugin.tar.gz")));

  const { contributions, ...headless } = settings;
  await writeFile(source, JSON.stringify(headless));
  assert.throws(() => run("dev"), error => error.status === 1 &&
    error.stderr.includes("preview_navigation_required") && error.stderr.includes("ui.navigation") &&
    error.stderr.includes("src/client/plugin.json") && error.stderr.includes("contributions"));
  run("build", "--replace");
  await writeFile(source, JSON.stringify(settings));
  run("build", "--replace");
  for (const key of ["formatVersion", "apiVersion"]) {
    for (const value of [undefined, settings[key] + 1]) {
      await writeFile(source, JSON.stringify({ ...settings, [key]: value }));
      assert.throws(() => run("build", "--replace"), error => error.stderr.includes(key));
    }
  }
  assert.deepEqual(JSON.parse(await readFile(join(target, "plugin.json"))), manifest);
  await writeFile(source, JSON.stringify(settings));
  for (const author of [
    { name: "Studio (北)", email: "team@example.org", url: "https://example.org" },
    "", undefined, "<team@example.org>", "team@example.org",
  ]) {
    await writeFile(path, JSON.stringify({ ...project, author }));
    run("build", "--replace");
    const built = JSON.parse(await readFile(join(target, "plugin.json")));
    if (typeof author === "object") assert.equal(built.author, author.name);
    else assert.equal(Object.hasOwn(built, "author"), false);
  }
});

test("pack compresses repetitive resources within the host expansion budget", async t => {
  const cwd = await mkdtemp(join(tmpdir(), "ekdys-archive-"));
  t.after(() => rm(cwd, { recursive: true, force: true }));
  const source = join(cwd, "client");
  await mkdir(join(source, "resources"), { recursive: true });
  const mask = Buffer.alloc(1024 * 1024);
  await writeFile(join(source, "resources/mask.bin"), mask);
  await writeFile(join(source, "plugin.js"), "globalThis.handle = () => true;");
  await writeFile(join(source, "plugin.json"), JSON.stringify({
    formatVersion: MANIFEST_VERSION, apiVersion: API_VERSION, name: "dev.example.mask",
    version: "1.0.0", target: "client", main: "plugin.js", permissions: [],
  }));
  const receipt = JSON.parse(execFileSync(process.execPath, [tool, "pack", "client", "out"], { cwd }));
  const archive = await readFile(join(cwd, "out/ekdys-plugin.tar.gz"));
  assert.equal(archive[9], 255, "the fallback compressor must also omit the build host");
  assert.equal(createHash("sha256").update(archive).digest("hex"), receipt.archiveSha256);
  assert.ok(gunzipSync(archive).length <= archive.length * 128);
  assert.ok(archive.length < mask.length);
});

test("production bundles preserve reflective calls and trim only statically unused resources", async t => {
  const cwd = await mkdtemp(join(tmpdir(), "ekdys-reflection-"));
  t.after(() => rm(cwd, { recursive: true, force: true }));
  const run = (...args) => execFileSync(process.execPath, [tool, ...args], { cwd, stdio: "pipe" });
  run("init", "--language", "js", "--name", "dev.example.reflect");
  const source = join(cwd, "src/client");
  const target = join(cwd, "dist/dev.example.reflect-v0.1.0/client");
  const modules = join(cwd, "node_modules");
  await mkdir(join(modules, "@ekdys"), { recursive: true });
  await symlink(fileURLToPath(new URL("../", import.meta.url)), join(modules, "@ekdys/plugin-sdk"), "junction");
  await mkdir(join(modules, "commands"));
  await writeFile(join(modules, "commands/package.json"), '{"type":"module","exports":"./index.js"}');
  await writeFile(join(modules, "commands/index.js"), `
    export class ShowPage {}
    export function FastAction() { return "called"; }
    export const unused = "unused-export";
    globalThis.registered = true;
  `);
  await writeFile(join(source, "preview.js"), 'globalThis.handle = () => "preview-only";');
  const files = ["dynamic.txt", "logo.png", "static.txt"];
  for (const name of files) await writeFile(join(source, "resources", name), name);
  async function build(code, expected) {
    await writeFile(join(source, "plugin.js"), code);
    run("build", "--replace");
    const manifest = JSON.parse(await readFile(join(target, "plugin.json")));
    assert.deepEqual(manifest.resources.map(item => item.name), expected);
    assert.equal(await readFile(join(target, "resources.bin"), "utf8"), expected.join(""));
    const script = await readFile(join(target, "plugin.js"), "utf8");
    assert.doesNotMatch(script, /unused-export|preview-only|sourceMappingURL/u);
    const context = { __ekdysResources: { readText: name => expected.includes(name) ? name : null } };
    runInNewContext(script, context);
    return context;
  }
  const fixed = `import { resources as data } from "@ekdys/plugin-sdk";
    globalThis.fixed = () => data.readText("static.txt");`;
  const direct = await build(fixed, ["logo.png", "static.txt"]);
  assert.equal(direct.fixed(), "static.txt");
  const reflected = await build(fixed + `
    import { FastAction, ShowPage } from "commands";
    const handlers = { FastAction, ShowPage };
    globalThis.handle = (key, method, file) => [
      Reflect.get(handlers, key).name, handlers.FastAction(), Reflect.get(data, method)(file)
    ];
  `, files);
  assert.equal(reflected.registered, true);
  for (const key of ["FastAction", "ShowPage"]) {
    assert.deepEqual([...reflected.handle(key, "readText", "dynamic.txt")], [key, "called", "dynamic.txt"]);
  }
  const dynamic = await build(fixed + `
    globalThis.handle = async file => (await import("@ekdys/plugin-sdk")).resources.readText(file);
  `, files);
  assert.equal(await dynamic.handle("dynamic.txt"), "dynamic.txt");
  await writeFile(join(source, "reader.js"), 'export { resources as reader } from "@ekdys/plugin-sdk";');
  const indirect = await build(fixed + `
    import { reader } from "./reader.js";
    globalThis.handle = name => reader.readText(name);
  `, files);
  assert.equal(indirect.handle("dynamic.txt"), "dynamic.txt");
  await build("globalThis.handle = () => true;", ["logo.png"]);
});
