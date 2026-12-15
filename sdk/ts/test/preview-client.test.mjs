import assert from "node:assert/strict";
import { mkdir, mkdtemp, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { findClient, previewProtocol } from "../tools/client.mjs";

test("preview discovery skips incompatible builds and honors an explicit application", async t => {
  const root = await mkdtemp(join(tmpdir(), "Ekdys 预览 "));
  const original = process.env.EKDYS_CLIENT;
  delete process.env.EKDYS_CLIENT;
  t.after(async () => {
    if (original === undefined) delete process.env.EKDYS_CLIENT;
    else process.env.EKDYS_CLIENT = original;
    await rm(root, { recursive: true, force: true });
  });

  async function bundle(mode, client) {
    const mac = process.platform === "darwin";
    const windows = process.platform === "win32";
    const app = mac ? join(root, "macos/Build/Products", mode, "Ekdys.app") :
      windows ? join(root, "windows", process.arch, "runner", mode) :
        join(root, "linux", process.arch, mode.toLowerCase(), "bundle");
    const file = join(app, mac ? "Contents/MacOS/Ekdys" : windows ? "Ekdys.exe" : "Ekdys");
    const assets = mac ? "Contents/Frameworks/App.framework/Resources" : "data";
    const info = join(app, assets, "flutter_assets/assets/build-info.json");
    await mkdir(dirname(file), { recursive: true });
    await mkdir(dirname(info), { recursive: true });
    await writeFile(file, "", { mode: 0o700 });
    await writeFile(info, JSON.stringify({ client }));
    return { app, file: await realpath(file) };
  }

  await bundle("Debug", { version: "0.1.1" });
  const current = await bundle("Release", { version: "0.1.1", pluginPreview: previewProtocol });
  assert.equal(await findClient(root), current.file);
  process.env.EKDYS_CLIENT = current.app;
  assert.equal(await findClient(), current.file);
  process.env.EKDYS_CLIENT = join(root, "missing");
  await assert.rejects(findClient(root), /Cannot run EKDYS_CLIENT/);
  process.env.EKDYS_CLIENT = "relative";
  await assert.rejects(findClient(root), /absolute path/);

  if (process.platform === "linux") {
    delete process.env.EKDYS_CLIENT;
    const path = process.env.PATH;
    t.after(() => { process.env.PATH = path; });
    await symlink(current.file, join(root, "Ekdys"));
    process.env.PATH = root;
    assert.equal(await findClient(), current.file);
  }
});
