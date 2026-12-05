/** Read-only access to the current invocation's installed plugin resources. */
export interface PluginResources {
  readBytes(name: string): Uint8Array | null;
  readText(name: string): string | null;
}

const host = globalThis as typeof globalThis & { __ekdysResources?: PluginResources };

export const resources: PluginResources = {
  readBytes: (name) => host.__ekdysResources?.readBytes(name) ?? null,
  readText: (name) => host.__ekdysResources?.readText(name) ?? null,
};
