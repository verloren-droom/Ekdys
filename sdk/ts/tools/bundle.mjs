export async function bundleScript(options, onInputs) {
  const { rolldown } = await import("rolldown").catch(error => {
    if (error.code !== "ERR_MODULE_NOT_FOUND") throw error;
    throw new Error("The Rolldown build dependency is missing. Run npm install in the plugin project.");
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
  try {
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
  } finally {
    try {
      // Even an initial parse failure can identify imported files to watch.
      if (onInputs) onInputs(await build.watchFiles);
    } finally {
      await build.close();
    }
  }
}

// Inspect the resolved module graph after tree shaking. Only the host icon
// is required when the plugin does not use the resource API.
function usedResources(context, entry) {
  const names = new Set(["logo.png"]);
  for (const [id, module] of Object.entries(entry.modules)) {
    if (!module.renderedExports.includes("resources")) continue;
    const sdk = context.getModuleInfo(id);
    if (!sdk || sdk.dynamicImporters.length) return;
    for (const importer of sdk.importers) {
      const code = context.getModuleInfo(importer)?.code;
      if (!code) return;
      const lang = importer.match(/\.([jt]sx?)$/u)?.[1] ?? "js";
      const program = context.parse(code, { lang });
      const bindings = new Set();
      let direct = false;
      for (const statement of program.body) {
        if (statement.source?.value !== "@ekdys/plugin-sdk") continue;
        if (statement.type !== "ImportDeclaration") return;
        direct = true;
        for (const specifier of statement.specifiers) {
          if (specifier.type !== "ImportSpecifier") return;
          if ((specifier.imported.name ?? specifier.imported.value) === "resources") bindings.add(specifier.local.name);
        }
      }
      if (!direct || (bindings.size && !staticReads(program, bindings, names))) return;
    }
  }
  return names;
}

// Only a direct call on a named SDK import proves which file is needed.
// Passing the reader around, re-exporting it or computing a name keeps the full set.
function staticReads(node, bindings, names) {
  if (node.type === "ImportDeclaration") return true;
  if (node.type === "CallExpression" && node.callee.name === "eval") return false;
  if (node.type === "Identifier" && bindings.has(node.name)) return false;
  if (node.type === "CallExpression" && node.callee.type === "MemberExpression" &&
      !node.callee.computed && bindings.has(node.callee.object.name) &&
      ["readBytes", "readText"].includes(node.callee.property.name)) {
    const [argument] = node.arguments;
    if (argument?.type !== "Literal" || typeof argument.value !== "string") return false;
    names.add(argument.value);
    return node.arguments.slice(1).every(item => staticReads(item, bindings, names));
  }
  for (const child of Object.values(node)) {
    if (child && typeof child === "object" && !staticReads(child, bindings, names)) return false;
  }
  return true;
}
