import { constants, linkSync, lstatSync, mkdirSync, renameSync, rmdirSync, unlinkSync } from "node:fs";
import { access, mkdir, mkdtempDisposable, writeFile } from "node:fs/promises";
import { basename, join, relative } from "node:path";
import { parseArgs } from "node:util";
import { fileInfo, info, jsonBytes, readJson } from "./files.mjs";

export const projectTargets = ["client", "server"];
export const projectFields = ["name", "version", "author", "description", "repository"];
const scripts = { check: "ekdys-plugin check", dev: "ekdys-plugin dev", build: "ekdys-plugin build --replace" };
const shared = "Edit shared fields in package.json before adding another target.";

export function targetOptions(args) {
  const { values } = parseArgs({ args, options: {
    target: { type: "string" }, project: { type: "string" },
  } });
  if (values.target !== undefined) validateTarget(values.target);
  return values;
}

function validateTarget(target) {
  if (!projectTargets.includes(target)) throw new Error(`Choose --target ${projectTargets.join(" or ")}.`);
}

function repositoryUrl(repository, slug) {
  if (repository === undefined) return;
  const url = typeof repository === "string" ? repository : repository?.url;
  if (typeof url !== "string") throw new Error("Set an HTTPS repository URL in package.json.");
  const location = url.replace(/^git\+(?=https:)/u, "").replace(/\.git(?=#|$)/u, "");
  const github = location.startsWith("https://github.com/");
  return github && !location.includes("#") ? `${location}#release=${slug}` : location;
}

function authorName(author) {
  if (author === undefined) return;
  const value = typeof author === "string" ? author : author?.name;
  if (typeof value !== "string") throw new Error("Set author to a name or an object with a name in package.json.");
  // npm person strings may append a private email and a homepage.
  const name = (typeof author === "string" ? value.split(/[<(]/u, 1)[0] : value).trim();
  if (!name || /\S@\S|:\/\//u.test(name)) return;
  return name;
}

function projectMetadata({ name, version, author, description, repository }) {
  if (typeof name !== "string") throw new Error("Set a reverse-domain name in package.json.");
  const slug = name.split(".").at(-1);
  return {
    name, version,
    author: authorName(author),
    description: description === "" ? undefined : description,
    repository: repositoryUrl(repository, slug),
  };
}

export async function readProject(project) {
  return projectMetadata(await readJson(join(project, "package.json")));
}

export function targetManifest(metadata, target, settings) {
  for (const field of Object.keys(settings)) {
    if (!["formatVersion", "apiVersion", "permissions", "dependencies", "contributions"].includes(field)) {
      throw new Error(`src/${target}/plugin.json: unknown field ${field}`);
    }
  }
  return { ...metadata, target, main: "plugin.js", ...settings };
}

function owned(path, expected) {
  const current = lstatSync(path, { bigint: true, throwIfNoEntry: false });
  if (current?.dev === expected.dev && current.ino === expected.ino) return current;
}

function unchanged(path, expected) {
  const current = owned(path, expected);
  return current?.mtimeNs === expected.mtimeNs && current.size === expected.size && current.mode === expected.mode;
}

// The staged copy keeps the marker's inode alive until after release.
function claim(path, owner) {
  const expected = lstatSync(owner, { bigint: true });
  try {
    linkSync(owner, path);
  } catch (error) {
    if (error.code !== "EEXIST") throw error;
    throw new Error(`Another initialization may be in progress. If it stopped, check ${path} for recovery details.`);
  }
  return {
    check() {
      if (!owned(path, expected)) throw new Error(`${path} changed during initialization`);
    },
    [Symbol.dispose]() {
      if (owned(path, expected)) unlinkSync(path);
    },
  };
}

function createDirectory(path, rollback) {
  mkdirSync(path);
  const created = lstatSync(path, { bigint: true });
  rollback.defer(() => {
    // A user may have started editing the new target during initialization.
    if (!owned(path, created)) return;
    try { rmdirSync(path); } catch (error) {
      if (!["ENOENT", "ENOTEMPTY", "EEXIST"].includes(error.code)) throw error;
    }
  });
}

function publishMetadata(path, previous, { backup, update, cleanup }) {
  const conflict = new Error(`${path} changed during initialization`);
  if (!previous) return linkSync(update, path);
  if (!unchanged(path, previous)) throw conflict;
  if (!update) return;

  // A rename over package.json could destroy an editor's concurrent save.
  // Claim the actual file, verify it, then publish only to an empty path.
  renameSync(path, backup);
  try {
    if (!unchanged(backup, previous)) throw conflict;
    linkSync(update, path);
  } catch (error) {
    try {
      linkSync(backup, path);
    } catch (restore) {
      cleanup.move();
      throw new AggregateError([error, restore], `Previous package.json saved at ${backup}`);
    }
    throw error;
  }
}

export async function initialize(project, options) {
  const target = options.target ?? "client";
  validateTarget(target);
  const language = options.language ?? "ts";
  if (language !== "ts" && language !== "js") throw new Error("Choose --language ts or js.");
  const path = join(project, "package.json");
  const previous = await info(path, { bigint: true });
  const metadata = previous ? await readJson(path) : { private: true };
  const original = JSON.stringify(metadata);
  const source = join(project, "src", target);
  const other = join(project, "src", projectTargets.find(name => name !== target));
  const changes = projectFields.filter(key => options[key] !== undefined && options[key] !== metadata[key]);
  const sibling = join(other, "plugin.json");
  if (previous && await fileInfo(sibling) && changes.length) throw new Error(shared);
  for (const key of changes) metadata[key] = options[key];
  const shortName = /^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/u;
  const npmName = options.name === undefined && typeof metadata.name === "string" && shortName.test(metadata.name);
  if (metadata.name === undefined || npmName) {
    const folder = basename(project).toLowerCase();
    const slug = metadata.name ?? (shortName.test(folder) ? folder : "my-plugin");
    metadata.name = `dev.example.${slug}`;
  }
  metadata.version ??= "0.1.0";
  metadata.type ??= "module";
  metadata.scripts ??= {};
  for (const [key, command] of Object.entries(scripts)) metadata.scripts[key] ??= command;
  const identity = projectMetadata(metadata);
  const { API_VERSION, MANIFEST_VERSION, MAX_JSON_BYTES, plugins } = await import("../dist/ekdys-sdk.js");
  const settings = { formatVersion: MANIFEST_VERSION, apiVersion: API_VERSION, permissions: [] };
  if (target === "client") {
    settings.contributions = [{ type: "ui.navigation", label: identity.name.split(".").at(-1) }];
  }
  plugins.parseManifest(JSON.stringify(targetManifest(identity, target, settings)));
  const compact = JSON.stringify(metadata);
  const changed = original !== compact;
  if (changed && Buffer.byteLength(compact) > MAX_JSON_BYTES) {
    throw new Error(`${path}: initialized package metadata exceeds ${MAX_JSON_BYTES} bytes`);
  }
  if (previous && changed) {
    if (!(previous.mode & 0o222n)) throw new Error(`${path} is read-only`);
    await access(path, constants.W_OK);
  }
  await mkdir(join(project, "src"), { recursive: true });
  await using cleanup = new AsyncDisposableStack();
  const { path: directory } = cleanup.use(await mkdtempDisposable(join(project, ".ekdys-init-")));
  const owner = join(directory, "owner");
  const backup = join(directory, "previous.json");
  await writeFile(owner, [
    `Process ${process.pid} started initializing src/${target}.`,
    `If it stopped, inspect src/${target} and ${basename(directory)} before removing src/.ekdys-init.`,
    previous && changed ? `If package.json is missing, look for the original at ${relative(project, backup)}.` : "",
  ].join("\n"), { mode: 0o600 });
  const update = changed ? join(directory, "package.json") : undefined;
  if (update) {
    const formatted = jsonBytes(metadata);
    await writeFile(update, formatted.length <= MAX_JSON_BYTES ? formatted : compact,
      { mode: previous && Number(previous.mode & 0o777n) });
  }
  async function stage(name, data) {
    const staged = join(directory, name);
    const destination = join(source, name);
    await writeFile(staged, data);
    const expected = await info(staged, { bigint: true });
    return rollback => {
      linkSync(staged, destination);
      rollback.defer(() => {
        if (unchanged(destination, expected)) unlinkSync(destination);
      });
    };
  }
  const entry = await stage(`plugin.${language}`, "");
  const preview = await stage(`preview.${language}`, 'import "./plugin.js";\n');
  const manifest = await stage("plugin.json", jsonBytes(settings));
  // Finish all staging before this short, synchronous commit. No locks are
  // held across asynchronous file writes or event-loop interruptions.
  {
    using guard = claim(join(project, "src", ".ekdys-init"), owner);
    using rollback = new DisposableStack();
    if (!previous && lstatSync(other, { throwIfNoEntry: false })) {
      throw new Error("Missing package.json for the other target.");
    }
    if (changes.length && lstatSync(sibling, { throwIfNoEntry: false })) throw new Error(shared);
    createDirectory(source, rollback);
    createDirectory(join(source, "resources"), rollback);
    createDirectory(join(source, "i18n"), rollback);
    entry(rollback);
    preview(rollback);
    manifest(rollback);
    guard.check();
    publishMetadata(path, previous, { backup, update, cleanup });
    rollback.move(); // The project now owns the initialized sources.
  }
  const command = target === "client" ? "dev" : "build";
  const next = metadata.scripts[command] === scripts[command]
    ? `npm run ${command}` : `npx --no-install ${scripts[command]}`;
  console.log(`Created ${source}. Implement plugin.${language}, then run ${next}.`);
}
