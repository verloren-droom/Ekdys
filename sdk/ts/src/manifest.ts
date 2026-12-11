import { ValidationError, readJson, rejectDuplicateKeys } from "./json.js";
import { validateContributions, type PluginContribution } from "./contribution.js";
import { apiProvider, type PluginApiScope } from "./plugin-api.js";
import { boundedText, displayTitle, dottedIdentifier, validUnicode } from "./validation.js";

export const MANIFEST_VERSION = 1 as const;
export const API_VERSION = 1 as const;
export const MAX_MANIFEST_BYTES = 16_384;

export const DEVICE_OPERATIONS = [
  "client.clipboard.read",
  "client.clipboard.write",
  "client.camera.capture",
  "client.microphone.record",
  "client.bluetooth.scan",
  "client.nfc.read",
  "client.haptics.pulse",
  "client.location.approximate",
  "client.notification.show",
  "client.https.request",
] as const;
export type DeviceOperation = typeof DEVICE_OPERATIONS[number];
export function isDeviceOperation(value: unknown): value is DeviceOperation {
  return DEVICE_OPERATIONS.some(operation => operation === value);
}

const CAPABILITIES = [
  ...DEVICE_OPERATIONS,
  "host.echo",
  "host.media.decode",
  "host.status",
  "host.app.handle",
  "host.event.subscribe",
  "host.event.read",
  "host.app.invoke",
  "host.record.read",
  "host.record.write",
  "host.storage.read",
  "host.storage.write",
  "client.peer.connect",
  "client.peer.listen",
  "client.account.invoke",
] as const;

export type Capability = typeof CAPABILITIES[number];

function isCapability(value: unknown): value is Capability {
  return CAPABILITIES.some(capability => capability === value);
}

/** Declare the capability, purpose and scope for trusted consent. Installation
 * and SDK validation grant nothing; optional denial disables that capability.
 */
export interface PermissionRequest {
  capability: Capability;
  scope: "self" | `app:${string}/main` | PluginApiScope;
  purpose: string;
  required: boolean;
}

/** Exact same-Host provider prerequisite; it grants no access to the provider's
 * data or APIs. A required provider must be enabled and remain authorized.
 */
export interface PluginDependency {
  id: string;
  version: string;
  required: boolean;
}

/** Bounded server/client declarations and a standalone script entry.
 * Declarations do not qualify client code execution, arbitrary services or hot upgrades.
 */
export interface PluginResource {
  name: string;
  bytes: number;
  sha256: string;
}

export interface PluginManifest {
  formatVersion: 1;
  id: string;
  version: string;
  publisher: string;
  description?: string;
  /** HTTPS repository URL with an optional #release=PLUGIN_SLUG selector. */
  repository?: string;
  apiVersion: 1;
  target: "server" | "client";
  entry: "plugin.js" | "plugin.lua";
  permissions: PermissionRequest[];
  dependencies?: PluginDependency[];
  contributions?: PluginContribution[];
  resources?: PluginResource[];
}

function invalid(path: string, message: string): never {
  throw new ValidationError("invalid_manifest", path, message);
}

function validVersion(value: unknown): value is string {
  return typeof value === "string" && /^(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}(?![\s\S])/u.test(value);
}

function record(value: unknown, path: string): Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    invalid(path, "expected an object");
  }
  return value as Record<string, unknown>;
}

function exactFields(
  value: Record<string, unknown>,
  fields: readonly string[],
  path: string,
  optionalFields: readonly string[] = [],
): void {
  for (const key of Object.keys(value)) {
    if (!fields.includes(key) && !optionalFields.includes(key)) invalid(path, "unknown field");
  }
  for (const key of fields) {
    if (!Object.hasOwn(value, key)) invalid(`${path}.${key}`, "required field");
  }
}

function identifier(value: unknown, path: string): asserts value is string {
  if (!dottedIdentifier(value)) {
    invalid(path, "expected a lowercase reverse-domain identifier of at most 96 bytes");
  }
}

function validRepositoryLocation(value: string): boolean {
  const [url, options, ...extra] = value.split("#");
  if (extra.length || !url || !validRepositoryUrl(url)) return false;
  if (options === undefined) return true;
  if (options.startsWith("release=")) {
    const slug = options.slice("release=".length);
    return slug.length <= 80 && /^[a-z0-9]+(?:-[a-z0-9]+)*$/u.test(slug);
  }
  let branch = false, path = false;
  for (const option of options.split("&")) {
    const [key, text, ...rest] = option.split("=");
    if (!text || rest.length || /[^a-zA-Z0-9_./-]/u.test(text)) return false;
    const parts = text.split("/");
    if (!parts.every(part => part.length >= 1 && part.length <= 64 && !part.startsWith("."))) return false;
    if (key === "branch" && !branch && !path && text.length <= 128 && !text.startsWith("-") &&
        !text.includes("..") && !/^[a-f0-9]{40}$/iu.test(text) &&
        parts.every(part => !part.endsWith(".") && !part.endsWith(".lock"))) branch = true;
    else if (key === "path" && !path && text.length <= 256 && parts.length <= 8) path = true;
    else return false;
  }
  return true;
}

function validRepositoryUrl(url: string): boolean {
  if (url.length > 512 || !url.startsWith("https://") || url.endsWith(".git")) return false;
  const [host, ...parts] = url.slice("https://".length).split("/");
  if (!host || !host.includes(".") || host.length > 253 || !host.split(".").every(label =>
    label.length >= 1 && label.length <= 63 && !label.startsWith("-") && !label.endsWith("-") &&
    !/[^a-z0-9-]/u.test(label))) return false;
  return (host === "github.com" ? parts.length === 2 : parts.length >= 1 && parts.length <= 8) &&
    parts.every(part => part.length >= 1 && part.length <= 100 && !part.startsWith(".") &&
      !/[^a-zA-Z0-9_.-]/u.test(part));
}

/** Parse untrusted manifest text. This does not install, enable, or grant anything. */
export function parseManifest(text: string): PluginManifest {
  const manifest = record(readJson(text, MAX_MANIFEST_BYTES, "invalid_manifest"), "$");
  rejectDuplicateKeys(text, "invalid_manifest");
  exactFields(manifest, [
    "formatVersion", "id", "version", "publisher", "apiVersion", "target", "entry", "permissions",
  ], "$", ["description", "repository", "dependencies", "contributions", "resources"]);
  if (manifest.formatVersion !== 1) invalid("$.formatVersion", "unsupported manifest version");
  identifier(manifest.id, "$.id");
  if (!validVersion(manifest.version)) invalid("$.version", "invalid product version");
  identifier(manifest.publisher, "$.publisher");
  if (manifest.apiVersion !== 1) invalid("$.apiVersion", "unsupported host API version");
  if (manifest.target !== "server" && manifest.target !== "client") invalid("$.target", "unsupported execution target");
  if (manifest.entry !== "plugin.js" && manifest.entry !== "plugin.lua") invalid("$.entry", "unknown script entry");
  if (!Array.isArray(manifest.permissions) || manifest.permissions.length > 8) {
    invalid("$.permissions", "expected an array of at most 8 permissions");
  }
  const seen = new Set<Capability>();
  const permissions: PermissionRequest[] = [];
  for (const [index, raw] of manifest.permissions.entries()) {
    const path = `$.permissions[${index}]`;
    const permission = record(raw, path);
    exactFields(permission, ["capability", "scope", "purpose", "required"], path);
    const capability = permission.capability;
    if (!isCapability(capability)) {
      invalid(`${path}.capability`, "unsupported capability");
    }
    const peerCapability = capability === "client.peer.connect" || capability === "client.peer.listen";
    const clientCapability = capability.startsWith("client.");
    if (capability !== "host.echo" && clientCapability !== (manifest.target === "client")) invalid(`${path}.capability`, "capability target mismatch");
    if (seen.has(capability)) invalid(`${path}.capability`, "duplicate capability");
    seen.add(capability);
    const crossApp = capability === "host.event.subscribe" || capability === "host.event.read" || capability === "host.app.invoke";
    if (crossApp && !(capability === "host.app.invoke" && apiProvider(permission.scope))) {
      if (typeof permission.scope !== "string" || !permission.scope.startsWith("app:") || !permission.scope.endsWith("/main")) invalid(`${path}.scope`, "unsupported scope");
      identifier(permission.scope.slice(4, -5), `${path}.scope`);
    } else if (!crossApp && permission.scope !== "self") invalid(`${path}.scope`, "unsupported scope");
    if (
      !boundedText(permission.purpose, 256, true) ||
      !validUnicode(permission.purpose)
    ) {
      invalid(`${path}.purpose`, "expected nonempty text of at most 256 UTF-8 bytes without controls");
    }
    if (typeof permission.required !== "boolean") invalid(`${path}.required`, "expected a boolean");
    if (isDeviceOperation(capability) && !capability.startsWith("client.clipboard.") && permission.required) invalid(`${path}.required`, "device access is optional");
    if (peerCapability && permission.required) invalid(`${path}.required`, "peer exchanges require on-use consent");
    permissions.push({ capability, scope: permission.scope as PermissionRequest["scope"], purpose: permission.purpose, required: permission.required });
  }
  const result: PluginManifest = {
    formatVersion: 1,
    id: manifest.id,
    version: manifest.version,
    publisher: manifest.publisher,
    apiVersion: 1,
    target: manifest.target,
    entry: manifest.entry,
    permissions,
  };
  if (Object.hasOwn(manifest, "resources")) {
    if (!Array.isArray(manifest.resources) || manifest.resources.length > 32) {
      invalid("$.resources", "expected an array of at most 32 resources");
    }
    const names = new Set<string>();
    let total = 0;
    result.resources = manifest.resources.map((raw, index) => {
      const path = `$.resources[${index}]`;
      const resource = record(raw, path);
      exactFields(resource, ["name", "bytes", "sha256"], path);
      const { name, bytes, sha256 } = resource;
      if (typeof name !== "string" || !/^[a-z]/.test(name) || name.length > 64 || /[^a-z0-9._-]/.test(name)
          || name.endsWith(".") || name.includes("..") || names.has(name)) {
        invalid(`${path}.name`, "expected a unique resource name");
      }
      if (typeof bytes !== "number" || !Number.isInteger(bytes) || bytes < 1 || bytes > 4 * 1024 * 1024) {
        invalid(`${path}.bytes`, "resource must contain 1 byte to 4 MiB");
      }
      if (typeof sha256 !== "string" || sha256.length !== 64 || /[^a-f0-9]/.test(sha256)) {
        invalid(`${path}.sha256`, "expected a lowercase SHA-256 digest");
      }
      names.add(name);
      total += bytes;
      return { name, bytes, sha256 };
    });
    if (total > 8 * 1024 * 1024) invalid("$.resources", "resources exceed 8 MiB in total");
  }
  if (Object.hasOwn(manifest, "repository")) {
    const url = manifest.repository;
    if (typeof url !== "string" || !validRepositoryLocation(url)) invalid("$.repository", "expected an HTTPS repository and a valid release selector");
    result.repository = url;
  }
  if (Object.hasOwn(manifest, "description")) {
    if (!displayTitle(manifest.description, 512)) {
      invalid("$.description", "expected visible single-line text of at most 512 UTF-8 bytes");
    }
    result.description = manifest.description;
  }
  if (Object.hasOwn(manifest, "dependencies")) {
    if (!Array.isArray(manifest.dependencies) || manifest.dependencies.length > 8) {
      invalid("$.dependencies", "expected an array of at most 8 dependencies");
    }
    const dependencies: PluginDependency[] = [];
    const dependencyIds = new Set<string>();
    for (const [index, raw] of manifest.dependencies.entries()) {
      const path = `$.dependencies[${index}]`;
      const dependency = record(raw, path);
      exactFields(dependency, ["id", "version", "required"], path);
      identifier(dependency.id, `${path}.id`);
      if (dependency.id === manifest.id) invalid(`${path}.id`, "self dependency");
      if (dependencyIds.has(dependency.id)) invalid(`${path}.id`, "duplicate dependency");
      if (!validVersion(dependency.version)) invalid(`${path}.version`, "invalid dependency version");
      if (typeof dependency.required !== "boolean") invalid(`${path}.required`, "expected a boolean");
      dependencyIds.add(dependency.id);
      dependencies.push({ id: dependency.id, version: dependency.version, required: dependency.required });
    }
    result.dependencies = dependencies;
  }
  if (Object.hasOwn(manifest, "contributions")) {
    const contributions = validateContributions(manifest.contributions, () =>
      invalid("$.contributions", "invalid contribution declaration"));
    if (contributions.some(contribution => contribution.type === "ui.server-connection") &&
        (manifest.target !== "client" || manifest.id.length > 64)) {
      invalid("$.contributions", "server connection requires a client plugin ID of at most 64 bytes");
    }
    if (contributions.some(contribution => contribution.type === "ui.administration") &&
        (manifest.target !== "server" || manifest.id.length > 64)) {
      invalid("$.contributions", "administration requires a server plugin ID of at most 64 bytes");
    }
    if (contributions.some(contribution => contribution.type === "api.export") &&
        (manifest.target !== "server" || !seen.has("host.app.handle") || !seen.has("host.storage.read"))) {
      invalid("$.contributions", "API exports require server application and storage read permissions");
    }
    if (contributions.some(contribution => contribution.type === "event.subscription")) {
      const subscriptions = ["host.event.subscribe", "host.event.read", "host.app.invoke"] as const;
      const scopes = subscriptions.map(capability => permissions.find(permission =>
        permission.capability === capability)?.scope);
      if (scopes[0] === undefined || scopes.some(scope => scope !== scopes[0])) {
        invalid("$.contributions", "event subscriptions require subscribe, read and invoke in the same scope");
      }
    }
    result.contributions = contributions;
  }
  if (seen.has("client.account.invoke") &&
      !result.contributions?.some(item => item.type === "ui.server-connection")) {
    invalid("$.contributions", "account invocation requires a server connection declaration");
  }
  const provider = apiProvider(permissions.find(item => item.capability === "host.app.invoke")?.scope);
  if (provider && !result.dependencies?.some(dependency => dependency.id === provider)) {
    invalid("$.dependencies", "API invocation requires a declared provider dependency");
  }
  return result;
}
