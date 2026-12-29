import { displayTitle, dottedIdentifier, hasExactFields, ownDataFields, shortIdentifier, utf8Bytes } from "./validation.js";

export type PluginApiScope = `api:${string}/${string}/1/${string}`;
export type PluginApiFields = Record<string, string>;
export type PluginApiField = { name: string; maxBytes: number };
export type PluginApiExport = {
  type: "api.export";
  api: string;
  version: 1;
  operation: string;
  input: PluginApiField[];
  output: PluginApiField[];
};

export type PluginApiSelection<Input extends PluginApiFields = PluginApiFields> = {
  consumer: string;
  scope: PluginApiScope;
  input: Input;
};
export type PluginApiInput<Input extends PluginApiFields, Output extends PluginApiFields> = {
  pluginApiVersion: 1;
  selection: PluginApiSelection<Input>;
  result?: Output;
};
export type PluginApiOutput<Output extends PluginApiFields> =
  { apiRequest: true } | { value: Output };
export type PluginApiHandler<Input extends PluginApiFields, Output extends PluginApiFields> =
  (input: PluginApiInput<Input, Output>) => PluginApiOutput<Output>;

export function apiProvider(scope: unknown): string | undefined {
  if (typeof scope !== "string" || !scope.startsWith("api:")) return;
  const [provider, api, version, operation, extra] = scope.slice(4).split("/", 5);
  if (dottedIdentifier(provider) && shortIdentifier(api) && version === "1" &&
      shortIdentifier(operation) && extra === undefined) return provider;
}

function fieldsValid(value: unknown): value is PluginApiField[] {
  if (!Array.isArray(value) || value.length < 1 || value.length > 8) return false;
  const seen = new Set<string>();
  return value.every(field => {
    if (!field || typeof field !== "object" || Array.isArray(field) ||
        !hasExactFields(field, ["name", "maxBytes"]) || !shortIdentifier(field.name) ||
        seen.has(field.name) || !Number.isInteger(field.maxBytes) || field.maxBytes < 1 ||
        field.maxBytes > 128) return false;
    seen.add(field.name);
    return true;
  });
}

export function validApiExport(value: Record<string, unknown>): value is PluginApiExport {
  return hasExactFields(value, ["type", "api", "version", "operation", "input", "output"]) &&
    value.type === "api.export" && shortIdentifier(value.api) && value.version === 1 &&
    shortIdentifier(value.operation) && fieldsValid(value.input) && fieldsValid(value.output);
}

/** Encode a selected plugin API operation for the trusted account plugincall input. */
export function createPluginApiRequest(selection: PluginApiSelection): string {
  const selected = ownDataFields(selection, ["consumer", "scope", "input"]);
  if (!selected || !dottedIdentifier(selected.consumer) || !apiProvider(selected.scope) ||
      !selected.input || typeof selected.input !== "object") throw new Error("invalid_plugin_api_input");
  const names = Object.keys(selected.input);
  if (names.length < 1 || names.length > 8) throw new Error("invalid_plugin_api_input");
  const input = ownDataFields(selected.input, names);
  if (!input || !names.every(name => shortIdentifier(name) && displayTitle(input[name]))) {
    throw new Error("invalid_plugin_api_input");
  }
  const request = "api " + JSON.stringify({ ...selected, input });
  if (utf8Bytes(request) > 512) throw new Error("invalid_plugin_api_input");
  return request;
}
