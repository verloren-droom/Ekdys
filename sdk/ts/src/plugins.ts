export { parseManifest } from "./manifest.js";
export { createPluginApiRequest as request } from "./plugin-api.js";

/** Install the single entry for this isolated worker, using its native request and response types. */
export function register<Args extends unknown[]>(handle: (...args: Args) => unknown): void {
  if (typeof handle !== "function") throw new TypeError("invalid_plugin_handler");
  if (Object.hasOwn(globalThis, "handle")) throw new Error("duplicate_plugin_handler");
  Object.assign(globalThis, { handle });
}
