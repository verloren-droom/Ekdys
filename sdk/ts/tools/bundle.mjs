export async function bundleScript(options) {
  const { rolldown } = await import("rolldown").catch(error => {
    if (error.code !== "ERR_MODULE_NOT_FOUND") throw error;
    throw new Error("Install the build dependency with npm install --save-dev rolldown@1.3.1");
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
    await build.close();
  }
}
