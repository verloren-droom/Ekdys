import { withCleanup } from "./errors.mjs";

export async function bundleScript(options, onInputs) {
  const { rolldown } = await import("rolldown").catch(error => {
    if (error.code !== "ERR_MODULE_NOT_FOUND") throw error;
    throw new Error("The Rolldown build dependency is missing. Run npm install in the plugin project.", { cause: error });
  });
  let selected;
  const usage = {
    name: "ekdys-resources",
    generateBundle(_, bundle) {
      const [entry] = Object.values(bundle);
      if (entry?.type === "chunk") selected = usedResources(this, entry);
    },
  };
  const build = await rolldown({ ...options, plugins: [...(options.plugins ?? []), usage] });
  return withCleanup(async () => {
    const { output } = await build.generate({
      file: "plugin.js", format: "iife", codeSplitting: false, sourcemap: false,
      minify: true, keepNames: true, comments: { jsdoc: false },
    });
    const [entry] = output;
    if (output.length !== 1 || entry.type !== "chunk" || !entry.isEntry ||
        entry.imports.length !== 0 || entry.dynamicImports.length !== 0) {
      throw new Error("Expected a single self-contained plugin script");
    }
    return { code: entry.code, selected };
  }, async () => {
    // Even an initial parse failure can identify imported files to watch.
    if (onInputs) onInputs(await build.watchFiles);
  }, () => build.close());
}

// Inspect the resolved module graph after tree shaking. Only the host icon
// is required when the plugin does not use the resource API.
function usedResources(context, entry) {
  const names = new Set(["logo.png"]);
  const readers = new Set();
  const players = new Set();
  for (const [id, module] of Object.entries(entry.modules)) {
    if (module.renderedExports.includes("resources")) readers.add(id);
    // A direct media.player call can bypass both namespace re-exports after
    // tree shaking. Recover the public SDK entry from the implementation.
    if (!module.renderedExports.includes("createMediaPlayer")) continue;
    const owners = context.getModuleInfo(id)?.importers.filter(parent =>
      context.getModuleInfo(parent)?.exports.includes("media"));
    if (!owners?.length) return;
    for (const owner of owners) players.add(owner);
  }
  for (const id of readers.union(players)) {
    const sdk = context.getModuleInfo(id);
    if (!sdk || sdk.dynamicImporters.length) return;
    for (const importer of sdk.importers) {
      const code = context.getModuleInfo(importer)?.code;
      if (!code) return;
      const lang = importer.match(/\.([jt]sx?)$/u)?.[1] ?? "js";
      const program = context.parse(code, { lang });
      const bindings = new Map();
      let direct = false;
      for (const statement of program.body) {
        if (statement.source?.value !== "@ekdys/plugin-sdk") continue;
        if (statement.type !== "ImportDeclaration") return;
        direct = true;
        for (const specifier of statement.specifiers) {
          if (specifier.type !== "ImportSpecifier") return;
          const api = specifier.imported.name ?? specifier.imported.value;
          if (api === "resources" && readers.has(id) || api === "media" && players.has(id)) {
            bindings.set(specifier.local.name, api);
          }
        }
      }
      if (!direct || (bindings.size && !staticReads(program, bindings, names))) return;
    }
  }
  return names;
}

function isPreview(property) {
  return property.name === "preview" || property.name === "parsePreview";
}

// Only a direct call on a named SDK import proves which file is needed.
// A property key such as { media: media.player(...) } is not a reference.
function staticReads(node, bindings, names) {
  if (node.type === "ImportDeclaration") return true;
  if (node.type === "Property" && !node.computed) return staticReads(node.value, bindings, names);
  if (node.type === "VariableDeclarator" && bindings.get(node.init?.name) === "media" &&
      node.id.type === "ObjectPattern" && node.id.properties.every(field =>
        field.type === "Property" && !field.computed && field.value.type === "Identifier" && isPreview(field.key))) return true;
  if (node.type === "CallExpression" && node.callee.name === "eval") return false;
  if (node.type === "Identifier" && bindings.has(node.name)) return false;
  if (node.type === "MemberExpression" && !node.computed) {
    if (bindings.get(node.object.name) === "media" && isPreview(node.property)) return true;
    return staticReads(node.object, bindings, names);
  }
  if (node.type === "CallExpression" && node.callee.type === "MemberExpression" && !node.callee.computed) {
    const { object, property } = node.callee;
    const api = bindings.get(object.name);
    if (api === "resources" && ["size", "load"].includes(property.name) ||
        api === "media" && property.name === "player") {
      const [argument, ...rest] = node.arguments;
      if (argument?.type !== "Literal" || typeof argument.value !== "string") return false;
      names.add(argument.value);
      return rest.every(item => staticReads(item, bindings, names));
    }
  }
  for (const child of Object.values(node)) {
    if (child && typeof child === "object" && !staticReads(child, bindings, names)) return false;
  }
  return true;
}
