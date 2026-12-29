import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { API_VERSION, MANIFEST_VERSION, RESOURCE_BLOCK_BYTES } from "../dist/ekdys-sdk.js";
import { writeArchive } from "../tools/archive.mjs";
import { formatError } from "../tools/errors.mjs";
import { readBlocks, withRegularFile } from "../tools/files.mjs";
import { checkDestination, packDirectory, publish } from "../tools/export.mjs";
import { withProgress } from "../tools/progress.mjs";
import { checkResources } from "../tools/resources.mjs";

const manifest = {
  formatVersion: MANIFEST_VERSION, apiVersion: API_VERSION, name: "dev.example.progress",
  version: "1.0.0", target: "client", main: "plugin.js", permissions: [],
};

async function temporary(t) {
  const cwd = await fs.mkdtemp(join(tmpdir(), "ekdys-progress-"));
  t.after(() => fs.rm(cwd, { recursive: true, force: true }));
  return cwd;
}

function replaceFileMethod(t, name, implementation) {
  const replacement = t.mock.method(fs, name, implementation);
  syncBuiltinESMExports();
  t.after(() => { replacement.mock.restore(); syncBuiltinESMExports(); });
}

test("quick transfers stay quiet, slow transfers report throttled byte counts", async t => {
  let now = 0;
  t.mock.method(performance, "now", () => now);
  const lines = [];
  const stream = { write: value => lines.push(value) };
  await withProgress("Copy", 8, advance => { advance(4); advance(4); }, { stream });
  assert.deepEqual(lines, []);
  const result = await withProgress("Copy", 8, advance => {
    now += 600;
    advance(2);
    advance(1);
    now += 1000;
    advance(3);
    advance(2);
    assert.equal(lines.length, 2);
    return "verified";
  }, { stream });
  assert.equal(result, "verified");
  assert.deepEqual(lines, ["Copy 25% (2/8 B)\n", "Copy 75% (6/8 B)\n", "Copy 100% (8/8 B)\n"]);
});

test("percentages do not round down exact integers or round up an unfinished transfer", async () => {
  const lines = [];
  const stream = { write: value => lines.push(value) };
  for (const [bytes, total, expected] of [[29, 100, 29], [Number.MAX_SAFE_INTEGER - 1, Number.MAX_SAFE_INTEGER, 99]]) {
    await withProgress("Copy", total, advance => {
      advance(bytes);
      advance(total - bytes);
    }, { large: true, stream });
    assert.equal(lines.shift(), `Copy ${expected}% (${bytes}/${total} B)\n`);
    assert.equal(lines.shift(), `Copy 100% (${total}/${total} B)\n`);
  }
});

test("a TTY gets a newline but no false completion after a late failure", async () => {
  const failure = new Error("cancelled");
  let log = "";
  const stream = { isTTY: true, write: value => { log += value; } };
  await assert.rejects(withProgress("Copy", 10, async advance => {
    advance(1);
    advance(4);
    advance(5);
    throw failure;
  }, { large: true, stream }), error => error === failure);
  assert.equal(log, "\rCopy 50% (5/10 B)\n");
  await withProgress("Copy", 10, advance => advance(10), { large: true, stream });
  assert.equal(log, "\rCopy 50% (5/10 B)\n\rCopy 100% (10/10 B)\n");
});

test("pack parses without executing and reports each compression pass separately from the JSON receipt", async t => {
  const cwd = await temporary(t);
  const directory = join(cwd, "input");
  const output = join(cwd, "packed");
  await fs.mkdir(join(directory, "resources"), { recursive: true });
  await fs.writeFile(join(directory, "plugin.json"), JSON.stringify(manifest));
  await fs.writeFile(join(directory, manifest.main), "function (");
  await assert.rejects(packDirectory(directory, output), SyntaxError);
  const script = "throw new Error('must never execute');";
  await fs.writeFile(join(directory, manifest.main), script);
  const bytes = 1024 * 1024 + 17;
  await fs.writeFile(join(directory, "resources/mask.bin"), Buffer.alloc(bytes));
  const tool = fileURLToPath(new URL("../tools/plugin.mjs", import.meta.url));
  const pack = (source, target) => spawnSync(process.execPath, [tool, "pack", source, target, "--pack-size-mib", "1"],
    { cwd, encoding: "utf8" });
  const result = pack(directory, output);
  assert.equal(result.status, 0, result.stderr);
  const archive = await fs.readFile(join(output, "ekdys-plugin.tar.gz"));
  assert.equal(JSON.parse(result.stdout).archiveSha256, createHash("sha256").update(archive).digest("hex"));
  const metadata = await fs.readFile(join(output, "plugin.json"));
  const total = bytes + metadata.length + Buffer.byteLength(script);
  assert.deepEqual(result.stderr.trim().split("\n").filter(line => line.includes("100%")), [
    `Packing resources 100% (${bytes}/${bytes} B)`,
    `Compressing archive 100% (${total}/${total} B)`,
    `Recompressing archive 100% (${total}/${total} B)`,
  ]);

  const built = JSON.parse(metadata);
  built.resourcePacks.indexSha256 = "0".repeat(64);
  await fs.writeFile(join(output, "plugin.json"), JSON.stringify(built));
  await checkResources(output, built);
  const failed = pack(output, "rejected");
  assert.equal(failed.status, 1);
  assert.equal(failed.stdout, "");
  assert.match(failed.stderr, /Resource index digest mismatch/u);
  assert.doesNotMatch(failed.stderr, /100%/u);
  assert.deepEqual((await fs.readdir(cwd)).sort(), ["input", "packed"]);
  await fs.truncate(join(output, "resources-1.bin"), 1);
  await assert.rejects(checkResources(output, built), /unexpected resource pack length/u);
});

test("resource checks validate only selected declarations without packing", async t => {
  const directory = await temporary(t);
  const folder = join(directory, "resources");
  await fs.mkdir(folder);
  for (const name of ["logo.png", "bad..name"]) await fs.writeFile(join(folder, name), name);
  await checkResources(directory, manifest, { selected: new Set(["logo.png"]) });
  await assert.rejects(checkResources(directory, manifest), /resource name/u);
  assert.deepEqual(await fs.readdir(directory), ["resources"]);
});

test("input read failures retain the original and disposal stacks, including streamed inputs", async t => {
  const path = join(await temporary(t), "input");
  await fs.writeFile(path, "x");
  const primary = new Error("stat failed");
  const cleanup = new Error("close failed");
  let closed = 0;
  const close = async () => { closed++; throw cleanup; };
  replaceFileMethod(t, "open", async () => ({
    stat: async () => { throw primary; },
    close,
    [Symbol.asyncDispose]: close,
  }));
  for (const attempt of [() => readBlocks(path, 1, 1).next(), () => withRegularFile(path, assert.fail)]) {
    await assert.rejects(attempt(), error => {
      const rendered = formatError(error);
      assert.ok(rendered.includes(primary.stack), rendered);
      assert.ok(rendered.includes(cleanup.stack), rendered);
      return true;
    });
  }
  assert.equal(closed, 2);
});

test("a failed archive close does not report a completed compression pass", async t => {
  const cwd = await temporary(t);
  const failure = new Error("close failed");
  const open = fs.open;
  replaceFileMethod(t, "open", async (...args) => {
    const file = await open(...args);
    return {
      write: (...args) => file.write(...args),
      close: async () => { await file.close(); throw failure; },
    };
  });
  let log = "";
  const files = { first: Buffer.from("abc"), second: Buffer.from("def") };
  await assert.rejects(writeArchive(join(cwd, "test.tgz"), files, undefined, {
    length: 0, large: true, parts: () => [], stream: { write: value => { log += value; } },
  }), error => error === failure);
  assert.equal(log, "Compressing archive 50% (3/6 B)\n");
});

test("replace streams prior packs and rejects aliases, gaps and unrelated files", async t => {
  const cwd = await temporary(t);
  const output = join(cwd, "out");
  const target = join(output, manifest.target);
  const release = join(output, "release");
  await fs.mkdir(target, { recursive: true });
  await fs.mkdir(release);
  const bytes = RESOURCE_BLOCK_BYTES;
  const sha256 = "0".repeat(64);
  await fs.writeFile(join(target, "plugin.json"), JSON.stringify({
    ...manifest, resources: [{ name: "sample.bin", bytes: bytes + 1, sha256 }],
    resourcePacks: { bytes, indexSha256: sha256 },
  }));
  for (const name of [manifest.main, "resources-1.bin", "resources-0.bin", ".DS_Store"]) {
    await fs.writeFile(join(target, name), name);
  }
  for (const name of ["checksums.json", `${manifest.name}-client-v${manifest.version}.tar.gz`]) {
    await fs.writeFile(join(release, name), name);
  }
  replaceFileMethod(t, "readdir", () => assert.fail("must not collect the entire directory"));
  const inspect = () => checkDestination(cwd, output, true);
  assert.ok(await inspect());
  const first = join(target, "resources-0.bin");
  for (const name of ["resources-00.bin", "resources-2.bin", "other.bin"]) {
    const alias = join(target, name);
    await fs.rename(first, alias);
    await assert.rejects(inspect(), /previous plugin build/u);
    await fs.rename(alias, first);
  }
  await fs.unlink(first);
  await assert.rejects(inspect(), /previous plugin build/u);
});

test("a failed restore keeps the original directory and both errors", async t => {
  const cwd = await temporary(t);
  const output = join(cwd, "out");
  await fs.mkdir(output);
  const expected = await fs.lstat(output, { bigint: true });
  const restore = new Error("restore failed");
  const rename = fs.rename;
  let saved;
  replaceFileMethod(t, "rename", async (from, to) => {
    if (to === output) throw restore;
    saved = to;
    return rename(from, to);
  });
  await assert.rejects(publish(output, expected, () => fs.writeFile(join(output, "unrelated"), "keep")), error =>
    error instanceof AggregateError && error.message.includes(saved) &&
    /previous plugin build/u.test(error.errors[0].message) && error.errors[1] === restore);
  assert.equal(await fs.readFile(join(saved, "unrelated"), "utf8"), "keep");
});
