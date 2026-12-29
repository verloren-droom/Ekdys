import { basename, dirname, join, sep } from "node:path";
import { compileTarget, locateTarget, previewEntry, readTarget } from "./build.mjs";
import { checkTypes } from "./check.mjs";
import { readProject } from "./project.mjs";
import { prepareResources, sameSelection } from "./resources.mjs";

export function requirePreviewEntry(target, { contributions }) {
  const client = target === "client";
  const entry = client ? "ui.navigation" : "ui.administration";
  if (!Array.isArray(contributions) || !contributions.some(item => item?.type === entry)) {
    const example = client ? { type: entry, label: "My plugin" } : { type: entry };
    const reason = client ? "Missing navigation entry (preview_navigation_required)" : "Missing administration entry";
    throw new Error(`Cannot preview ${target} plugin. ${reason}. Add ${JSON.stringify(example)} to contributions in src/${target}/plugin.json.`);
  }
}

// A file inside a resource directory can also be an imported module. A changed
// or unknown dependency graph always takes precedence over static selection.
export function previewChange(file, directory, shared, imported, selected) {
  if (!file) return "project";
  const name = basename(file);
  const folder = dirname(file);
  if (folder === join(directory, "i18n") && (name === "messages.d.ts" || name.startsWith("."))) return;
  for (const root of [join(directory, "resources"), shared]) {
    if (file === root) return "resources";
    if (!file.startsWith(root + sep)) continue;
    const used = folder !== root || !selected || selected.has(name);
    if (imported.has(file)) return used ? "project" : "script";
    return used ? "resources" : undefined;
  }
  if (folder === directory && /^plugin\.[jt]s$/i.test(name)) return "entry";
  return /\.[cm]?[jt]sx?$/i.test(file) ? "script" : "project";
}

export async function buildPreview(project, target, cached, changes, onInputs, signal) {
  let refresh = !cached || changes.has("project");
  if (!refresh && changes.has("entry")) {
    const entry = await locateTarget(project, target);
    refresh = !entry?.size || entry.input !== cached.files.input;
  }
  const files = refresh ? await readTarget(project, target, await readProject(project)) : cached.files;
  if (!files) throw new Error(`Preview requires src/${target}/plugin.json and a plugin entry.`);
  const { parsed } = files;
  requirePreviewEntry(target, parsed);
  let { source, selected } = cached ?? {};
  signal?.throwIfAborted();
  if (refresh || changes.has("entry") || changes.has("script")) {
    const preview = await previewEntry(files);
    let imported;
    const bundle = await compileTarget(project, files, { preview, onInputs(paths) {
      imported = paths;
      onInputs(paths);
    } });
    signal?.throwIfAborted();
    await checkTypes(project, [preview], { signal, onInputs: types => onInputs([...imported, ...types]) });
    signal?.throwIfAborted();
    source = Buffer.from(bundle.code);
    selected = bundle.selected;
  }
  if (!refresh && !changes.has("resources") && sameSelection(selected, cached.selected)) {
    return { ...cached, source };
  }
  const prepared = await prepareResources(files.directory, parsed, { shared: join(project, "resources"), selected, signal });
  // Only the temporary preview has zero grants. The complete manifest was validated first.
  const contributions = parsed.contributions?.filter(item =>
    target === "server" ? item.type === "ui.administration" : item.type.startsWith("ui."));
  // Keep the same compact encoding used to validate the resource table.
  const manifest = parsed.permissions.length || contributions?.length !== parsed.contributions?.length
    ? Buffer.from(JSON.stringify({ ...prepared.parsed, permissions: [], contributions })) : prepared.manifest;
  return { files, source, selected, manifest, resources: prepared.resources };
}
