/** Byte offsets apply before decoding, including for UTF-8 text. */
export interface ResourceLoadOptions {
  type?: "bytes" | "text";
  offset?: number;
  length?: number;
}

const host = globalThis as typeof globalThis & {
  __ekdysResources?: { load: typeof load; size: typeof size };
};

export function load(name: string, options: ResourceLoadOptions & { type: "text" }): string | null;
export function load(name: string, options?: ResourceLoadOptions & { type?: "bytes" }): Uint8Array | null;
export function load(name: string, options?: ResourceLoadOptions): Uint8Array | string | null;
export function load(name: string, options?: ResourceLoadOptions): Uint8Array | string | null {
  return host.__ekdysResources?.load(name, options) ?? null;
}

export function size(name: string): number | null {
  return host.__ekdysResources?.size(name) ?? null;
}
