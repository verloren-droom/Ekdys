export async function bundleScript(options, onInputs) {
  const { rolldown } = await import("rolldown").catch(error => {
    if (error.code !== "ERR_MODULE_NOT_FOUND") throw error;
    throw new Error("The Rolldown build dependency is missing. Run npm install in the plugin project.");
  });
  const build = await rolldown(options);
  try {
    const { output } = await build.generate({
      file: "plugin.js", format: "iife", minify: true, sourcemap: false, comments: { jsdoc: false },
    });
    const [entry] = output;
    if (output.length !== 1 || entry.type !== "chunk" || !entry.isEntry ||
        entry.imports.length !== 0 || entry.dynamicImports.length !== 0) {
      throw new Error("Expected a single self-contained plugin script");
    }
    return entry.code;
  } finally {
    try {
      // Even an initial parse failure can identify imported files to watch.
      if (onInputs) onInputs(await build.watchFiles);
    } finally {
      await build.close();
    }
  }
}
