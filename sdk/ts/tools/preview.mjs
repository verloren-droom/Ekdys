import { spawn } from "node:child_process";
import { once } from "node:events";
import { watch } from "node:fs";
import { basename, dirname, isAbsolute, join, sep } from "node:path";
import { createInterface } from "node:readline";
import { parseArgs } from "node:util";
import { jsonBytes, readJson } from "./files.mjs";
import { readProject } from "./project.mjs";
import { prepareResources } from "./resources.mjs";
import { compileTarget, locateTarget, readTarget } from "./build.mjs";
import { findClient, previewProtocol } from "./client.mjs";

export function previewOptions(args) {
  const { values } = parseArgs({ args, options: {
    target: { type: "string" }, project: { type: "string" },
  } });
  if (values.target !== undefined && !["client", "server"].includes(values.target)) {
    throw new Error("Choose --target client or server.");
  }
  return values;
}

function requirePreviewEntry(target, { contributions }) {
  const client = target === "client";
  const entry = client ? "ui.navigation" : "ui.administration";
  if (!Array.isArray(contributions) || !contributions.some(item => item?.type === entry)) {
    const example = client ? { type: entry, label: "My plugin" } : { type: entry };
    const reason = client ? "Missing navigation entry (preview_navigation_required)" : "Missing administration entry";
    throw new Error(`Cannot preview ${target} plugin. ${reason}. Add ${JSON.stringify(example)} to contributions in src/${target}/plugin.json.`);
  }
}

async function build(project, target, cached, onInputs) {
  const files = cached?.files ?? await readTarget(project, target, await readProject(project));
  if (!files) throw new Error(`Preview requires src/${target}/plugin.json and a plugin entry.`);
  const { parsed } = files;
  const administration = target === "server";
  requirePreviewEntry(target, parsed);
  const { code, selected } = await compileTarget(project, files, { preview: true, onInputs });
  const source = Buffer.from(code);
  if (cached && (selected === cached.selected || selected && cached.selected &&
      selected.size === cached.selected.size && selected.isSubsetOf(cached.selected))) {
    return { ...cached, source };
  }
  const prepared = await prepareResources(files.directory, parsed, { shared: join(project, "resources"), selected });
  // Validate the complete source manifest first. Only the temporary copy has zero grants.
  const contributions = parsed.contributions?.filter(item =>
    administration ? item.type === "ui.administration" : item.type.startsWith("ui."));
  const metadata = parsed.permissions.length || contributions?.length !== parsed.contributions?.length
    ? jsonBytes({ ...prepared.parsed, permissions: [], contributions }) : prepared.manifest;
  return { files, source, selected, manifest: metadata, resources: prepared.resources };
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

export async function previewPlugin(project, { buildDirectory, target: selected } = {}) {
  let target;
  const candidates = selected ? [selected] : ["client", "server"];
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
  const other = target === "client" ? "server" : "client";
  let imported = new Set();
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

  const translations = join(source, target, "i18n");
  function schedule(file) {
    if (stopping) return;
    if (file && dirname(file) === translations &&
        (basename(file) === "messages.d.ts" || basename(file).startsWith("."))) return;
    if (!file || !/\.[cm]?[jt]sx?$/i.test(file) ||
        file.startsWith(join(source, target, "resources") + sep) || file.startsWith(shared + sep) ||
        (["plugin.js", "plugin.ts"].includes(basename(file)) && file !== cached?.files.input)) {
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
    const current = revision;
    let result;
    try {
      result = await build(project, target, reloadMetadata ? undefined : cached, inputs);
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
      if (line !== previewProtocol) return;
      started = true;
      clearTimeout(startup);
      try {
        observe(source, true, name => name.split(sep)[0] !== other || imported.has(join(source, name)));
        observe(project, false, name => {
          if (name === "resources") {
            try { watchResources(); } catch (error) { stop(error); }
            return true;
          }
          return name === "package.json" || external.get(project)?.has(name);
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
