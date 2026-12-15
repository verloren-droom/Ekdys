import { spawn } from "node:child_process";
import { once } from "node:events";
import { constants, watch } from "node:fs";
import { access, stat } from "node:fs/promises";
import { homedir } from "node:os";
import { basename, dirname, isAbsolute, join, sep } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { compileTarget, locateTarget, readTarget, runPython } from "./build.mjs";

const sdk = fileURLToPath(new URL("../", import.meta.url));

function clientLocations() {
  const selected = process.env.EKDYS_CLIENT;
  if (selected) {
    if (!isAbsolute(selected)) throw new Error("EKDYS_CLIENT must be an absolute path to the Ekdys executable.");
    return [selected];
  }
  switch (process.platform) {
    case "darwin":
      return ["/Applications", join(homedir(), "Applications")]
        .map(folder => join(folder, "Ekdys.app", "Contents", "MacOS", "Ekdys"));
    case "win32":
      return [process.env.LOCALAPPDATA && join(process.env.LOCALAPPDATA, "Programs"), process.env.ProgramFiles]
        .filter(Boolean).map(folder => join(folder, "Ekdys", "Ekdys.exe"));
    case "linux":
      return [join(homedir(), ".local/bin/Ekdys"), "/usr/local/bin/Ekdys", "/usr/bin/Ekdys", "/opt/Ekdys/Ekdys"];
    default:
      return [];
  }
}

async function findClient(localClient) {
  const locations = clientLocations();
  if (localClient && !process.env.EKDYS_CLIENT) locations.unshift(localClient);
  for (const path of locations) {
    try {
      await access(path, constants.X_OK);
      if ((await stat(path)).isFile()) return path;
    } catch (error) {
      if (!["ENOENT", "ENOTDIR", "EACCES"].includes(error.code)) throw error;
    }
  }
  throw new Error("Install the Ekdys desktop client or set EKDYS_CLIENT to its executable path.");
}

async function build(project, cached, onInputs, packager) {
  const client = cached?.client ?? await readTarget(project, "client");
  if (!client) throw new Error("Preview requires src/client/plugin.json and a client entry.");
  const source = Buffer.from(await compileTarget(project, client, { preview: true, onInputs }));
  if (!source.length || source.length > 1024 * 1024) throw new Error("Expected a nonempty script of at most 1 MiB.");
  if (cached) return { ...cached, source };

  // Validate the complete source manifest first. Only the temporary copy has zero grants.
  const metadata = client.parsed.permissions.length
    ? JSON.stringify({ ...client.parsed, permissions: [] }) : client.rendered;
  const data = runPython(packager, [
    "scripts.build.plugin", client.directory, "--prepare-resources", join(project, "resources"),
  ], metadata);
  const end = 4 + data.readUInt32BE(0);
  return { client, source, manifest: data.subarray(4, end), resources: data.subarray(end) };
}

function send(stream, result) {
  const header = Buffer.alloc(12);
  if (!result) {
    stream.write(header);
    return;
  }
  const { manifest, source, resources } = result;
  header.writeUInt32BE(manifest.length, 0);
  header.writeUInt32BE(source.length, 4);
  header.writeUInt32BE(resources.length, 8);
  stream.write(header);
  stream.write(manifest);
  stream.write(source);
  if (resources.length) stream.write(resources);
}

export async function previewPlugin(project, { packager = sdk, localClient } = {}) {
  if (!await locateTarget(project, "client")) {
    throw new Error("Run dev from a plugin source project with src/client/plugin.json and plugin.ts or plugin.js. Install exported packages in Ekdys.");
  }
  const executable = await findClient(localClient);
  const child = spawn(executable, ["--plugin-preview"], {
    cwd: dirname(executable), stdio: ["pipe", "pipe", "inherit"], detached: process.platform !== "win32",
  });
  const closed = once(child, "close");
  const lines = createInterface({ input: child.stdout });
  const watchers = new Map();
  const source = join(project, "src");
  const shared = join(project, "resources");
  let external = new Map();
  let cached;
  let reloadMetadata = true;
  let building;
  let timer;
  let revision = 0;
  let started = false;
  let displayed = false;
  let ready = false;
  let dirty = true;
  let stopping = false;
  let failure;
  const startup = setTimeout(() => stop(new Error("Update Ekdys to a version supporting plugin preview.")), 15000);

  function stop(error) {
    if (stopping) return;
    stopping = true;
    failure = error;
    clearTimeout(timer);
    child.stdin.end();
    timer = setTimeout(() => child.kill("SIGKILL"), 3000);
  }

  const interrupt = () => stop();
  process.on("SIGINT", interrupt);
  process.on("SIGTERM", interrupt);
  child.stdin.on("error", interrupt);

  function schedule(file) {
    if (stopping) return;
    if (!file || !/\.[cm]?[jt]sx?$/i.test(file) ||
        file.startsWith(join(source, "client", "resources") + sep) || file.startsWith(shared + sep) ||
        (["plugin.js", "plugin.ts"].includes(basename(file)) && file !== cached?.client.input)) {
      reloadMetadata = true;
    }
    revision++;
    clearTimeout(timer);
    timer = setTimeout(() => {
      dirty = true;
      refresh();
    }, 35);
  }

  function observe(folder, recursive, accepts) {
    const watcher = watch(folder, { recursive }, (_, name) => {
      if (!name || accepts(name)) schedule(name && join(folder, name));
    });
    watcher.on("error", stop);
    watchers.set(folder, watcher);
  }

  function watchResources() {
    watchers.get(shared)?.close();
    watchers.delete(shared);
    try {
      observe(shared, true, () => true);
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
    }
  }

  function inputs(files) {
    if (stopping) return;
    const next = new Map();
    for (const file of files) {
      if (!isAbsolute(file) || file.startsWith(source + sep) || file.startsWith(shared + sep)) continue;
      const folder = dirname(file);
      if (!next.has(folder)) next.set(folder, new Set());
      next.get(folder).add(basename(file));
    }
    for (const folder of external.keys()) {
      if (folder !== project && !next.has(folder)) {
        watchers.get(folder)?.close();
        watchers.delete(folder);
      }
    }
    external = next;
    for (const folder of external.keys()) {
      if (!watchers.has(folder)) observe(folder, false, name => external.get(folder)?.has(name));
    }
  }

  async function compile() {
    const current = revision;
    let result;
    try {
      result = await build(project, reloadMetadata ? undefined : cached, inputs, packager);
    } catch (error) {
      console.error(error.message);
    }
    if (stopping) return;
    if (current !== revision) {
      ready = true;
      refresh();
      return;
    }
    // Editors can report several writes or replace a file with identical content.
    // Keep the updated dependency graph even when the rendered build is unchanged.
    const previous = cached;
    cached = result;
    reloadMetadata = false;
    if (previous && result && result.source.equals(previous.source) &&
        result.manifest.equals(previous.manifest) && result.resources.equals(previous.resources)) {
      ready = true;
      return;
    }
    send(child.stdin, result);
  }

  function refresh() {
    if (!ready || !dirty || stopping) return;
    ready = false;
    dirty = false;
    building = compile().catch(stop);
  }

  lines.on("line", line => {
    if (stopping) return;
    if (!started) {
      if (line !== "ekdys-preview-v1") return;
      started = true;
      clearTimeout(startup);
      try {
        observe(source, true, name => name.split(sep)[0] !== "server");
        observe(project, false, name => {
          if (name === "resources") {
            try { watchResources(); } catch (error) { stop(error); }
            return true;
          }
          return external.get(project)?.has(name);
        });
        watchResources();
      } catch (error) {
        stop(error);
        return;
      }
    } else if (line === "preview-ready") {
      console.log(displayed ? "Preview refreshed." : "Preview ready. Save to refresh. Press Ctrl+C to stop.");
      displayed = true;
    } else if (line === "preview-error") {
      cached = undefined;
    } else return;
    ready = true;
    refresh();
  });

  try {
    const [code] = await closed;
    if (failure) throw failure;
    if (!stopping && !started) throw new Error("Ekdys did not start the preview. Check the installed client version.");
    if (!stopping && code !== 0) throw new Error("The plugin preview stopped unexpectedly.");
  } finally {
    stopping = true;
    clearTimeout(startup);
    clearTimeout(timer);
    lines.close();
    for (const watcher of watchers.values()) watcher.close();
    await building;
    process.off("SIGINT", interrupt);
    process.off("SIGTERM", interrupt);
  }
}
