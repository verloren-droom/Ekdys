import { spawn } from "node:child_process";
import { once } from "node:events";
import { watch } from "node:fs";
import { basename, dirname, isAbsolute, join, sep } from "node:path";
import { createInterface } from "node:readline";
import { readJson } from "./files.mjs";
import { projectTargets } from "./project.mjs";
import { formatError } from "./errors.mjs";
import { buildPreview, previewChange, requirePreviewEntry } from "./preview-build.mjs";
import { withProgress } from "./progress.mjs";
import { locateTarget } from "./build.mjs";
import { findClient, previewProtocol } from "./client.mjs";

async function send(stream, result) {
  const header = Buffer.alloc(16);
  // The completion callback applies backpressure and also settles on close.
  const write = data => new Promise((resolve, reject) => {
    stream.write(data, error => error ? reject(error) : resolve());
  });
  if (!result) return write(header);
  const { manifest, source, resources } = result;
  header.writeUInt32BE(manifest.length, 0);
  header.writeUInt32BE(source.length, 4);
  header.writeBigUInt64BE(BigInt(resources.length), 8);
  await write(header);
  await write(manifest);
  await write(source);
  return withProgress("Sending preview resources", resources.length, async advance => {
    for await (const block of resources.chunks()) {
      await write(block);
      advance(block.length);
    }
  }, resources);
}

export async function previewPlugin(project, { buildDirectory, target: selected } = {}) {
  let target;
  const candidates = selected ? [selected] : projectTargets;
  for (const candidate of candidates) {
    const files = await locateTarget(project, candidate);
    if (files) {
      requirePreviewEntry(candidate, await readJson(files.manifestPath));
      target = candidate;
      break;
    }
  }
  if (!target) {
    throw new Error(`Run dev from a plugin source project with a ${candidates.join(" or ")} entry.`);
  }
  const executable = await findClient(buildDirectory);
  console.log(`Previewing src/${target} with ${executable}`);
  const child = spawn(executable, ["--plugin-preview"], {
    cwd: dirname(executable), stdio: ["pipe", "pipe", "inherit"], detached: process.platform !== "win32",
  });
  const closed = once(child, "close");
  const lines = createInterface({ input: child.stdout });
  const watchers = new Map();
  const source = join(project, "src");
  const shared = join(project, "resources");
  const unused = projectTargets.filter(name => name !== target);
  let imported = new Set();
  let external = new Map();
  let cached;
  const changes = new Set(["project"]);
  const directory = join(source, target);
  let checking;
  let building;
  let timer;
  let started = false;
  let displayed = false;
  let ready = false;
  let stopping = false;
  const failures = new Set();
  const startup = setTimeout(() => stop(new Error("Update Ekdys to a version supporting plugin preview.")), 15000);

  function stop(error) {
    if (error && !(stopping && ["EPIPE", "ERR_STREAM_DESTROYED", "ERR_STREAM_WRITE_AFTER_END"].includes(error.code))) {
      failures.add(error);
    }
    if (stopping) return;
    stopping = true;
    checking?.abort();
    clearTimeout(startup);
    clearTimeout(timer);
    child.stdin.end();
    timer = setTimeout(() => child.kill("SIGKILL"), 3000);
  }

  const interrupt = () => stop();
  process.on("SIGINT", interrupt);
  process.on("SIGTERM", interrupt);
  child.stdin.on("error", stop);
  lines.on("error", stop);

  function schedule(file) {
    if (stopping) return;
    const change = previewChange(file, directory, shared, imported, ready && !changes.size ? cached?.selected : undefined);
    if (!change) return;
    changes.add(change);
    checking?.abort();
    clearTimeout(timer);
    timer = setTimeout(() => {
      timer = undefined;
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
    imported = new Set(files);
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
    checking = new AbortController();
    const { signal } = checking;
    let result;
    try {
      result = await buildPreview(project, target, cached, changes, inputs, signal);
    } catch (error) {
      if (error !== signal.reason) {
        if (stopping) throw error;
        console.error(formatError(error));
      }
    } finally {
      checking = undefined;
    }
    if (stopping) return;
    if (signal.aborted) {
      ready = true;
      refresh();
      return;
    }
    // Editors can report several writes or replace a file with identical content.
    // Keep the updated dependency graph even when the rendered build is unchanged.
    const previous = cached;
    cached = result;
    changes.clear();
    if (previous && result && result.source.equals(previous.source) &&
        result.manifest.equals(previous.manifest)) {
      ready = true;
      return;
    }
    await send(child.stdin, result);
  }

  function refresh() {
    if (!ready || timer || !changes.size || stopping) return;
    ready = false;
    building = compile().catch(stop);
  }

  lines.on("line", line => {
    if (stopping) return;
    if (!started) {
      if (line !== previewProtocol) return;
      started = true;
      clearTimeout(startup);
      try {
        observe(source, true, name => !unused.includes(name.split(sep)[0]) || imported.has(join(source, name)));
        observe(project, false, name => {
          if (name === "resources") {
            try { watchResources(); } catch (error) { stop(error); }
            return true;
          }
          return name === "package.json" || name === "tsconfig.json" || name.endsWith(".d.ts") ||
            external.get(project)?.has(name);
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
      if (cached) console.error("Ekdys rejected the preview. Check the desktop preview window for details.");
      cached = undefined;
    } else return;
    ready = true;
    refresh();
  });

  try {
    const [code, signal] = await closed;
    if (!stopping && !started) throw new Error("Ekdys did not start the preview. Check the installed client version.");
    if (!stopping && code !== 0) throw new Error(`The plugin preview stopped unexpectedly (${signal ?? code}).`);
  } catch (error) {
    failures.add(error);
  } finally {
    stopping = true;
    checking?.abort();
    clearTimeout(startup);
    clearTimeout(timer);
    process.off("SIGINT", interrupt);
    process.off("SIGTERM", interrupt);
    for (const handle of [lines, ...watchers.values()]) {
      try { handle.close(); } catch (error) { failures.add(error); }
    }
    await building;
  }
  if (failures.size > 1) throw new AggregateError(failures, "Preview failed.");
  if (failures.size) throw failures.values().next().value;
}
