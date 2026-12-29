import assert from "node:assert/strict";
import processes, { spawnSync } from "node:child_process";
import { getEventListeners } from "node:events";
import files, { writeFileSync } from "node:fs";
import fs, { mkdir, mkdtemp, readFile, readdir, realpath, rm, writeFile } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { MAX_JSON_BYTES, MAX_MANIFEST_BYTES, plugins } from "../dist/ekdys-sdk.js";
import { formatError, withCleanup } from "../tools/errors.mjs";
import { buildPreview, previewChange } from "../tools/preview-build.mjs";
import { initialize, readProject } from "../tools/project.mjs";

const tool = fileURLToPath(new URL("../dist/ekdys-plugin.mjs", import.meta.url));

function replaceBuiltin(t, module, name, method) {
  const replacement = t.mock.method(module, name, method);
  syncBuiltinESMExports();
  t.after(() => { replacement.mock.restore(); syncBuiltinESMExports(); });
}

async function directory(t) {
  const cwd = await realpath(await mkdtemp(join(tmpdir(), "ekdys check ")));
  t.after(() => rm(cwd, { recursive: true, force: true }));
  return cwd;
}

async function project(t) {
  const cwd = await directory(t);
  const write = (name, contents) => writeFile(join(cwd, name), contents);
  const run = (...args) => spawnSync(process.execPath, [tool, ...args], {
    cwd, encoding: "utf8", env: { ...process.env, PATH: cwd },
  });
  const success = (...args) => {
    const { status, stdout, stderr } = run(...args);
    assert.equal(status, 0, stderr);
    return stdout;
  };
  const failure = (...args) => {
    const { status, stdout, stderr } = run(...args);
    assert.equal(status, 1);
    assert.equal(stdout, "");
    assert.match(stderr, /\n +at /);
    return stderr;
  };
  success("init", "--name", "dev.example.checks");
  return { cwd, write, success, failure };
}

test("competing targets cannot both publish different identities, with or without an npm project", async t => {
  t.mock.method(console, "log", () => {});
  for (const existing of [
    undefined,
    { name: "notes", scripts: { dev: "custom" } },
    // Client can use this project without a rewrite, server would rename it.
    { name: "dev.example.client", type: "module", version: "1.0.0", scripts: { check: "a", dev: "custom", build: "b" } },
  ]) {
    const cwd = await directory(t);
    const path = join(cwd, "package.json");
    if (existing) await writeFile(path, JSON.stringify(existing));
    const targets = ["client", "server"];
    const results = await Promise.allSettled(targets.map(target =>
      initialize(cwd, { target, name: "dev.example." + target })));
    const successful = targets.filter((_, index) => results[index].status === "fulfilled");
    assert.equal(successful.length, 1);
    assert.deepEqual(await readdir(join(cwd, "src")), successful);
    const pkg = JSON.parse(await readFile(path));
    assert.equal(pkg.name, "dev.example." + successful[0]);
    if (existing) assert.equal(pkg.scripts.dev, "custom");
    const other = targets.find(target => target !== successful[0]);
    const original = await fs.stat(path, { bigint: true });
    await initialize(cwd, { target: other });
    const current = await fs.stat(path, { bigint: true });
    assert.equal(current.ino, original.ino);
    assert.equal(current.mtimeNs, original.mtimeNs);
    assert.deepEqual((await readdir(cwd)).sort(), ["package.json", "src"]);
  }
});

test("initialization creates missing project directories", async t => {
  t.mock.method(console, "log", () => {});
  const cwd = join(await directory(t), "nested", "notes");
  await initialize(cwd, { language: "js" });
  assert.equal(JSON.parse(await readFile(join(cwd, "package.json"))).name, "dev.example.notes");
  assert.deepEqual(await readdir(join(cwd, "src")), ["client"]);
  assert.equal(await readFile(join(cwd, "src/client/plugin.js"), "utf8"), "");
});

test("initialization keeps large package metadata readable or leaves the original in place", async t => {
  t.mock.method(console, "log", () => {});
  const cwd = await directory(t);
  const path = join(cwd, "package.json");
  const extra = Array(Math.floor(MAX_JSON_BYTES / Buffer.byteLength('["备注"]'))).fill("备注");
  const metadata = { name: "dev.example.notes", extra, padding: "" };
  metadata.padding = "x".repeat(MAX_JSON_BYTES - Buffer.byteLength(JSON.stringify(metadata)));
  const original = JSON.stringify(metadata);
  await writeFile(path, original);
  await assert.rejects(initialize(cwd, {}), /package\.json/);
  assert.equal(await readFile(path, "utf8"), original);
  assert.deepEqual(await readdir(cwd), ["package.json"]);

  delete metadata.padding;
  assert.ok(Buffer.byteLength(JSON.stringify(metadata, null, 2)) > MAX_JSON_BYTES);
  await writeFile(path, JSON.stringify(metadata));
  await initialize(cwd, {});
  assert.equal((await readProject(cwd)).name, metadata.name);
  assert.deepEqual(JSON.parse(await readFile(path, "utf8")).extra, extra);
});

test("initialization leaves a complete read-only package in place, even for the first target", async t => {
  t.mock.method(console, "log", () => {});
  const cwd = await directory(t);
  const path = join(cwd, "package.json");
  const contents = JSON.stringify({
    name: "dev.example.notes", version: "1.0.0", type: "module", scripts: { check: "a", dev: "b", build: "c" },
  });
  await writeFile(path, contents);
  await fs.chmod(path, 0o444);
  replaceBuiltin(t, files, "renameSync", assert.fail);
  const before = await fs.stat(path, { bigint: true });
  await initialize(cwd, {});
  const after = await fs.stat(path, { bigint: true });
  assert.equal(after.ino, before.ino);
  assert.equal(after.ctimeNs, before.ctimeNs);
  assert.equal(await readFile(path, "utf8"), contents);
});

test("initialization cannot replace read-only metadata to add missing fields", async t => {
  const cwd = await directory(t);
  const path = join(cwd, "package.json");
  await writeFile(path, '{"name":"notes"}');
  await fs.chmod(path, 0o444);
  replaceBuiltin(t, files, "renameSync", assert.fail);
  await assert.rejects(initialize(cwd, {}), /package\.json is read-only/);
  assert.equal(await readFile(path, "utf8"), '{"name":"notes"}');
  assert.deepEqual(await readdir(cwd), ["package.json"]);
});

test("initialization stops if it loses ownership and leaves the other marker alone", async t => {
  const cwd = await directory(t);
  const marker = join(cwd, "src/.ekdys-init");
  const { linkSync } = files;
  replaceBuiltin(t, files, "linkSync", (from, to) => {
    linkSync(from, to);
    if (to !== join(cwd, "src/client/preview.ts")) return;
    files.renameSync(marker, join(cwd, "moved"));
    writeFileSync(marker, "other");
  });
  await assert.rejects(initialize(cwd, {}), /\.ekdys-init changed during initialization/);
  await assert.rejects(initialize(cwd, {}), /Another initialization may be in progress/);
  assert.deepEqual((await readdir(cwd)).sort(), ["moved", "src"]);
  assert.deepEqual(await readdir(join(cwd, "src")), [".ekdys-init"]);
  assert.equal(await readFile(marker, "utf8"), "other");
});

test("failed initialization preserves concurrent package edits and hand-written source files", async t => {
  const cwd = await directory(t);
  const path = join(cwd, "package.json");
  const source = join(cwd, "src/client");
  await writeFile(path, '{"name":"notes"}');
  const { linkSync } = files;
  replaceBuiltin(t, files, "linkSync", (from, to) => {
    linkSync(from, to);
    if (to !== join(source, "preview.ts")) return;
    writeFileSync(path, '{"name":"edited"}');
    writeFileSync(join(source, "plugin.ts"), "my edits");
    writeFileSync(join(source, "resources/photo"), "my photo");
  });
  await assert.rejects(initialize(cwd, {}), /package\.json changed during initialization/);
  assert.equal(await readFile(path, "utf8"), '{"name":"edited"}');
  assert.deepEqual((await readdir(source)).sort(), ["plugin.ts", "resources"]);
  assert.equal(await readFile(join(source, "plugin.ts"), "utf8"), "my edits");
  assert.equal(await readFile(join(source, "resources/photo"), "utf8"), "my photo");
  assert.deepEqual((await readdir(cwd)).sort(), ["package.json", "src"]);
});

test("a package replacement during the final rename is restored, never overwritten", async t => {
  const cwd = await directory(t);
  const path = join(cwd, "package.json");
  await writeFile(path, '{"name":"notes"}');
  const { renameSync } = files;
  replaceBuiltin(t, files, "renameSync", (from, to) => {
    assert.equal(from, path);
    const replacement = join(cwd, "edited");
    writeFileSync(replacement, '{"name":"other"}');
    renameSync(replacement, from);
    renameSync(from, to);
  });
  await assert.rejects(initialize(cwd, {}), /package\.json changed during initialization/);
  assert.equal(await readFile(path, "utf8"), '{"name":"other"}');
  assert.deepEqual(await readdir(join(cwd, "src")), []);
  assert.deepEqual((await readdir(cwd)).sort(), ["package.json", "src"]);
});

test("when restoring would overwrite a newer package, both versions remain recoverable", async t => {
  const cwd = await directory(t);
  const path = join(cwd, "package.json");
  await writeFile(path, '{"name":"notes"}');
  const { renameSync } = files;
  let backup;
  replaceBuiltin(t, files, "renameSync", (from, to) => {
    renameSync(from, to);
    backup = to;
    writeFileSync(path, '{"name":"edited"}');
  });
  await assert.rejects(initialize(cwd, {}), error =>
    error instanceof AggregateError && error.message.includes(backup));
  assert.equal(await readFile(path, "utf8"), '{"name":"edited"}');
  assert.equal(await readFile(backup, "utf8"), '{"name":"notes"}');
  assert.deepEqual(await readdir(join(cwd, "src")), []);
});

test("interrupted initialization points both targets to the untouched package backup", async t => {
  const cwd = await directory(t);
  const contents = '{"name":"notes"}';
  await writeFile(join(cwd, "package.json"), contents);
  const module = new URL("../tools/project.mjs", import.meta.url);
  const child = spawnSync(process.execPath, ["--input-type=module", "-e", `
    import files from "node:fs";
    import { syncBuiltinESMExports } from "node:module";
    import { initialize } from ${JSON.stringify(module)};
    const { renameSync } = files;
    files.renameSync = (from, to) => {
      renameSync(from, to);
      process.kill(process.pid, "SIGKILL");
    };
    syncBuiltinESMExports();
    await initialize(process.cwd(), {});
  `], { cwd, encoding: "utf8" });
  assert.ifError(child.error);
  assert.ok(child.signal === "SIGKILL" || child.status > 0, child.stderr);
  const marker = join(cwd, "src/.ekdys-init");
  const details = await readFile(marker, "utf8");
  const backup = join((await readdir(cwd)).find(name => name.startsWith(".ekdys-init-")), "previous.json");
  assert.ok(details.includes(backup));
  for (const target of ["client", "server"]) {
    await assert.rejects(initialize(cwd, { target }), error => error.message.includes(marker));
  }
  assert.equal(await readFile(marker, "utf8"), details);
  assert.equal(await readFile(join(cwd, backup), "utf8"), contents);
});

test("check follows the selected TS and JS graphs without running plugins or exporting files", async t => {
  const { cwd, write, success, failure } = await project(t);
  assert.match(failure("init", "--target", "../other"), /Choose --target/);
  success("init", "--target", "server", "--language", "js");
  await write("src/client/plugin.ts", 'const state: number = 2; throw new Error(String(state));');
  await write("src/server/plugin.js", 'const state = "bad"; state.toFixed();');
  // A resource is data, even if it happens to have a declaration file extension.
  await write("src/client/resources/asset.d.ts", "this is not a declaration");
  await write("src/server/invalid.d.ts", "export type Never = ;");
  assert.match(success("check", "--target", "client"), /Checked client/);
  assert.match(failure("check"), /src[/\\]server[/\\]invalid\.d\.ts/u);
  await rm(join(cwd, "src/server/invalid.d.ts"));
  assert.match(failure("check", "--target", "server"), /TS2551|TS2339/);
  await write("src/server/plugin.js", 'const state = 1; throw new Error(String(state));');
  assert.match(success("check"), /Checked client, server/);
  await write("src/client/preview.ts", 'const wrong: number = "bad";');
  assert.match(failure("check"), /preview\.ts\(1,\d+\): error TS2322/);
  assert.deepEqual((await readdir(cwd)).sort(), ["package.json", "src"]);
  success("build"); // An unused preview cannot block a production build.
  const path = join(cwd, "dist/dev.example.checks-v0.1.0/release/checksums.json");
  const prior = await readFile(path);
  await write("src/client/plugin.ts", "let unused = 5;");
  assert.match(failure("build", "--replace"), /TS6133/);
  assert.deepEqual(await readFile(path), prior);
  assert.deepEqual((await readdir(cwd)).sort(), ["dist", "package.json", "src"]);
});

test("project settings apply to checked dependencies and cannot emit or disable checking", async t => {
  const { cwd, write, success, failure } = await project(t);
  await write("tsconfig.json", JSON.stringify({
    compilerOptions: { strict: true, noCheck: true, incremental: true, outDir: "generated",
      module: "ESNext", moduleResolution: "Bundler", paths: { "local/*": ["./src/*"] } },
  }));
  await write("src/values.ts", 'export const answer = "wrong";');
  await write("src/client/plugin.ts", 'import { answer } from "local/values"; const value: number = answer; Object.assign(globalThis, { value });');
  assert.match(failure("check"), /plugin\.ts\(1,\d+\): error TS2322/);
  await write("src/values.ts", "export const answer = 1;");
  success("check");
  assert.deepEqual((await readdir(cwd)).sort(), ["package.json", "src", "tsconfig.json"]);
  await write("src/client/plugin.json", "{]");
  const diagnostics = failure("check");
  assert.match(diagnostics, /plugin\.json:/);
  assert.match(diagnostics, /Caused by /);
});

test("removing preview permissions keeps large resource manifests within the host budget", async t => {
  const { cwd, write } = await project(t);
  const modules = join(cwd, "node_modules/@ekdys");
  await mkdir(modules, { recursive: true });
  await fs.symlink(fileURLToPath(new URL("../", import.meta.url)), join(modules, "plugin-sdk"), "junction");
  await write("src/client/plugin.ts", 'import { resources } from "@ekdys/plugin-sdk"; Object.assign(globalThis, { load: resources.load });');
  const config = JSON.parse(await readFile(join(cwd, "src/client/plugin.json")));
  config.permissions.push({ capability: "client.notification.show", scope: "self", purpose: "提醒", required: false });
  await write("src/client/plugin.json", JSON.stringify(config));
  const names = Array.from({ length: 128 }, (_, i) => `resource-${i}.txt`);
  for (const name of names) await write(`src/client/resources/${name}`, "x");
  const preview = await buildPreview(cwd, "client", undefined, new Set(), () => {});
  assert.ok(preview.manifest.length <= MAX_MANIFEST_BYTES);
  const manifest = plugins.parseManifest(preview.manifest.toString());
  assert.ok(Buffer.byteLength(JSON.stringify(manifest, null, 2)) > MAX_MANIFEST_BYTES);
  assert.deepEqual(manifest.permissions, []);
  assert.deepEqual(manifest.contributions, config.contributions);
  assert.deepEqual(manifest.resources.map(item => item.name), names.sort());
});

test("resource changes reuse checked code and only selected inputs trigger work", async t => {
  const { cwd, write } = await project(t);
  const directory = join(cwd, "src/client");
  const shared = join(cwd, "resources");
  const resource = join(shared, "logo.png");
  const imported = new Set();
  await mkdir(shared);
  await write("resources/logo.png", "a");
  await write("src/client/plugin.ts", "Object.assign(globalThis, { active: true });");
  const first = await buildPreview(cwd, "client", undefined, new Set(), files => {
    for (const path of files) imported.add(path);
  });
  assert.equal(previewChange(resource, directory, shared, imported, first.selected), "resources");
  const extra = join(directory, "resources/unused.ts");
  assert.equal(previewChange(extra, directory, shared, imported, first.selected), undefined);
  assert.equal(previewChange(extra, directory, shared, imported, undefined), "resources");
  imported.add(extra);
  assert.equal(previewChange(extra, directory, shared, imported, first.selected), "script");
  assert.equal(previewChange(extra, directory, shared, imported, new Set(["unused.ts"])), "project");
  assert.equal(previewChange(extra, directory, shared, imported, undefined), "project");
  await write("resources/logo.png", "bc");
  const updated = await buildPreview(cwd, "client", first, new Set(["resources"]), () => assert.fail("rebuilt script"));
  assert.equal(updated.source, first.source);
  assert.equal(updated.resources.length, 2);
  assert.notDeepEqual(updated.manifest, first.manifest);
  const cancelled = AbortSignal.abort();
  await assert.rejects(buildPreview(cwd, "client", updated, new Set(["resources"]), assert.fail, cancelled),
    error => error === cancelled.reason);
});

test("cancelling a live preview reaps the native compiler before discarding its inputs", async t => {
  const { cwd, write } = await project(t);
  await write("src/client/plugin.ts", "Object.assign(globalThis, { active: true });");
  const controller = new AbortController();
  const { signal } = controller;
  const { spawn } = processes;
  let compiler;
  let closed = false;
  let config;
  replaceBuiltin(t, processes, "spawn", (command, args, options) => {
    const child = spawn(command, args, options);
    if (!compiler && args.includes("--project")) {
      compiler = child;
      config = args[args.indexOf("--project") + 1];
      child.once("close", () => { closed = true; });
      child.once("spawn", () => controller.abort(new Error("preview changed")));
    }
    return child;
  });
  const start = (onInputs, signal) => buildPreview(cwd, "client", undefined, new Set(), onInputs, signal);
  await assert.rejects(start(() => assert.ok(!signal.aborted), signal), error => error === signal.reason);
  assert.match(basename(compiler.spawnfile), /^tsc(?:\.exe)?$/u);
  assert.ok(compiler.killed && closed && compiler.stdout.closed);
  assert.equal(getEventListeners(signal, "abort").length, 0);
  await assert.rejects(readdir(dirname(config)), { code: "ENOENT" });
  assert.ok((await start(() => {})).source.length);
});

test("diagnostics retain causes, original identities and every rollback, never extra fields", async () => {
  const inner = Object.assign(new Error("original detail"), { payload: "private data" });
  const primary = new Error("publication", { cause: inner });
  const cleanup = new Error("cleanup");
  const attempted = [];
  await assert.rejects(withCleanup(() => { throw primary; }, () => {}), error => error === primary);
  await assert.rejects(withCleanup(() => { throw primary; },
    () => { attempted.push(1); throw cleanup; }, () => attempted.push(2)), error => {
    assert.equal(error.suppressed, primary);
    assert.equal(error.error, cleanup);
    inner.cause = primary;
    const rendered = formatError(error);
    for (const source of [primary, inner, cleanup]) assert.ok(rendered.includes(source.stack));
    assert.doesNotMatch(rendered, /private data/);
    return true;
  });
  assert.deepEqual(attempted, [1, 2]);
});
