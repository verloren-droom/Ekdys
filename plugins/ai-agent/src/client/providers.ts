import {parseJsonValue, utf8Bytes, type DeviceResult, type JsonValue} from "../../../../sdk/ts/dist/ekdys-sdk.js";
import providers from "../providers.json";

type JsonObject = {[key: string]: JsonValue};
type NamedProvider = keyof typeof providers;
export type Provider = NamedProvider | "custom";
export type Connection = {provider: NamedProvider} | {provider: "custom"; url: string};
export type Model = {provider: Provider; model: string};
export type Catalog = {models: string[]; more: boolean; limits?: Record<string, number>};
type Reply = {answer: string; inputTokens?: number};

const ANSWER_BYTES = 1024;
const CATALOG_BYTES = 3072;
const RESPONSE_BYTES = 4096;
const MAX_MODELS = 64;
const MAX_INPUT_TOKENS = 10_000_000;
const OUTPUT_TOKENS = 512;
const EDIT_FORMAT = "When suggesting changes to existing source lines supplied by the user, present one fenced diff per existing file. Use counted unified @@ hunks with unchanged context and accurate line numbers. Keep independent changes in separate hunks. If the original is missing, ask for it. Never claim to have edited a file.";
const MODEL_ID = /^[A-Za-z0-9][A-Za-z0-9._-]{0,95}$/u;
const UNSAFE_REPLY = /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u061c\u200e\u200f\u2028-\u202e\u2066-\u2069]/gu;

const completionResponse = [
  "/choices/0/finish_reason", "/choices/0/message/role", "/choices/0/message/content", "/usage/prompt_tokens",
];
const inference = {
  openai: {
    path: "/v1/responses", authentication: "bearer",
    response: ["/status", "/output/*/type", "/output/*/role", "/output/*/content/*/type", "/output/*/content/*/text", "/usage/input_tokens"],
  },
  anthropic: {
    path: "/v1/messages", authentication: "x-api-key",
    headers: {"anthropic-version": "2023-06-01"},
    response: [
      "/role", "/stop_reason", "/content/*/type", "/content/*/text", "/usage/input_tokens",
      "/usage/cache_creation_input_tokens", "/usage/cache_read_input_tokens",
    ],
  },
  deepseek: {path: "/chat/completions", authentication: "bearer", response: completionResponse},
  google: {
    path: "/v1beta/models/{object}:generateContent", authentication: "x-goog-api-key",
    response: [
      "/candidates/0/finishReason", "/candidates/0/content/parts/*/text", "/candidates/0/content/parts/*/thought",
      "/usageMetadata/promptTokenCount",
    ],
  },
  custom: {path: "", authentication: "bearer", response: completionResponse},
};
const catalogPaths: Record<NamedProvider, string> = {
  openai: "/v1/models", anthropic: "/v1/models", deepseek: "/models", google: "/v1beta/models",
};

export const providerIds: Provider[] = [...Object.keys(providers) as NamedProvider[], "custom"];

export function providerName(provider: Provider): string {
  return provider === "custom" ? "Custom gateway" : providers[provider].label;
}

function gateway(value: string) {
  if (value.length > 240) return null;
  const match = /^https:\/\/([a-z0-9.-]+)(?::([0-9]{1,5}))?(\/[A-Za-z0-9._~/-]*)?$/u.exec(value);
  if (!match) return null;
  const host = match[1]!, port = match[2], path = match[3] ?? "";
  if (!host.includes(".") || !host.split(".").every(part => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/u.test(part)) ||
      (port !== undefined && (Number(port) < 1 || Number(port) > 65535 || String(Number(port)) !== port)) ||
      path.includes("//") || path.split("/").some(part => part === "." || part === "..")) return null;
  const origin = `https://${host}${port !== undefined && port !== "443" ? `:${port}` : ""}`;
  const base = path.endsWith("/") ? path.slice(0, -1) : path;
  if (!base) return {origin, binding: "/v1/chat/completions", catalog: "/v1/models"};
  if (base.endsWith("/v1")) return {origin, binding: `${base}/chat/completions`, catalog: `${base}/models`};
  if (path.endsWith("/chat/completions")) {
    return {origin, binding: path, catalog: path.slice(0, -"/chat/completions".length) + "/models"};
  }
  return null;
}

export function validGateway(value: string): boolean {
  return gateway(value) !== null;
}

function address(connection: Connection) {
  const {provider} = connection;
  if (provider === "custom") {
    const parsed = gateway(connection.url);
    if (!parsed) throw new Error("invalid_gateway_state");
    return parsed;
  }
  return {origin: `https://${providers[provider].host}`, binding: inference[provider].path, catalog: catalogPaths[provider]};
}

function transport(connection: Connection, label: string, recipient: string, binding: string) {
  return {
    scope: connection.provider, recipient, binding, label, authentication: inference[connection.provider].authentication,
  };
}

function versionHeaders(provider: Provider) {
  const protocol = inference[provider];
  return "headers" in protocol ? {headers: protocol.headers} : {};
}

export function catalogRequest(connection: Connection, mode: "configure" | "read" = "configure"): string {
  const {origin, binding, catalog} = address(connection);
  const response = connection.provider === "google" ?
    ["/models/*/name", "/models/*/inputTokenLimit", "/models/*/supportedGenerationMethods/*", "/nextPageToken"] :
    ["/data/*/id", "/has_more"];
  return JSON.stringify({
    mode, ...transport(connection, providerName(connection.provider), origin + catalog, binding),
    ...versionHeaders(connection.provider), response,
  });
}

function body(provider: Provider, model: string): JsonObject {
  const input = {$input: true};
  const message = {role: "user", content: input};
  switch (provider) {
    case "openai":
      return {model, input, instructions: EDIT_FORMAT, max_output_tokens: OUTPUT_TOKENS, store: false};
    case "anthropic":
      return {model, system: EDIT_FORMAT, messages: [message], max_tokens: OUTPUT_TOKENS};
    case "deepseek":
    case "custom":
      return {model, messages: [{role: "system", content: EDIT_FORMAT}, message], max_tokens: OUTPUT_TOKENS};
    case "google":
      return {
        systemInstruction: {parts: [{text: EDIT_FORMAT}]},
        contents: [{role: "user", parts: [{text: input}]}],
        generationConfig: {maxOutputTokens: OUTPUT_TOKENS},
      };
  }
}

export function modelRequest(connection: Connection, model: string, mode: "select" | "send"): string {
  const {origin, binding} = address(connection);
  const recipient = origin + binding.replace("{object}", model);
  const target = transport(connection, model, recipient, binding);
  return JSON.stringify(mode === "select" ? {mode, ...target} : {
    mode, ...target, ...versionHeaders(connection.provider),
    body: body(connection.provider, model), response: inference[connection.provider].response,
  });
}

function object(value: JsonValue | undefined): JsonObject | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value : null;
}

function property(value: JsonValue | undefined, key: string): JsonValue | undefined {
  return object(value)?.[key];
}

function count(value: JsonValue | undefined): number | undefined {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 && value <= MAX_INPUT_TOKENS ?
    value : undefined;
}

export function readResponse(result?: DeviceResult): {body: JsonObject; truncated: boolean} | null {
  if (result?.status !== "ok" || !("text" in result) || typeof result.text !== "string" ||
      utf8Bytes(result.text) > RESPONSE_BYTES) return null;
  try {
    const envelope = object(parseJsonValue(result.text));
    const body = object(envelope?.body);
    if (envelope && Object.keys(envelope).length === 2 && body && typeof envelope.truncated === "boolean") {
      return {body, truncated: envelope.truncated};
    }
  } catch {
    return null;
  }
  return null;
}

export function readCatalog(provider: Provider, result?: DeviceResult): Catalog | null {
  const receipt = readResponse(result);
  if (!receipt) return null;
  const {body, truncated} = receipt;
  const google = provider === "google";
  const rows = google ? body.models : body.data;
  if (!Array.isArray(rows)) return null;

  const models: string[] = [];
  const limits: Record<string, number> = Object.create(null) as Record<string, number>;
  const seen = new Set<string>();
  const catalog: Catalog = {
    models, more: truncated || body.has_more === true || (typeof body.nextPageToken === "string" && body.nextPageToken !== ""),
  };
  let bytes = '{"models":[],"more":false}'.length;
  for (const row of rows) {
    let id = property(row, google ? "name" : "id");
    if (typeof id !== "string") continue;
    if (google) {
      const methods = property(row, "supportedGenerationMethods");
      if (!id.startsWith("models/") || !Array.isArray(methods) || !methods.includes("generateContent")) continue;
      id = id.slice("models/".length);
    }
    if (!MODEL_ID.test(id) || seen.has(id)) continue;
    const limit = google ? count(property(row, "inputTokenLimit")) : undefined;
    // The validated model ID contains only unescaped ASCII.
    const limitBytes = limit ? id.length + String(limit).length + 4 + (catalog.limits ? 0 : ',"limits":{}'.length) : 0;
    bytes += id.length + 3 + limitBytes;
    if (models.length === MAX_MODELS || bytes > CATALOG_BYTES) {
      catalog.more = true;
      break;
    }
    models.push(id);
    if (limit) {
      limits[id] = limit;
      catalog.limits = limits;
    }
    seen.add(id);
  }
  return models.length ? catalog : null;
}

function inputTokens(provider: Provider, response: JsonObject): number | undefined {
  if (provider === "google") return count(property(response.usageMetadata, "promptTokenCount"));
  const usage = response.usage;
  if (provider === "deepseek" || provider === "custom") return count(property(usage, "prompt_tokens"));
  let total = count(property(usage, "input_tokens"));
  if (provider === "anthropic" && total !== undefined) {
    for (const field of ["cache_creation_input_tokens", "cache_read_input_tokens"]) {
      const raw = property(usage, field);
      if (raw == null) continue;
      const extra = count(raw);
      if (extra === undefined) return undefined;
      total += extra;
    }
  }
  return count(total);
}

function textParts(parts: JsonValue | undefined, accepts: (part: JsonValue) => boolean): string | null {
  if (!Array.isArray(parts)) return null;
  let text = "";
  for (const part of parts) {
    if (!accepts(part)) continue;
    const value = property(part, "text");
    if (typeof value !== "string") return null;
    text += value;
  }
  return text;
}

function extractText(provider: Provider, response: JsonObject) {
  switch (provider) {
    case "openai": {
      const {output, status} = response;
      if (!Array.isArray(output) || (status !== "completed" && status !== "incomplete")) return null;
      let text = "";
      for (const message of output) {
        if (property(message, "type") !== "message" || property(message, "role") !== "assistant") continue;
        const part = textParts(property(message, "content"), part => property(part, "type") === "output_text");
        if (part === null) return null;
        text += part;
      }
      return {text, partial: status === "incomplete"};
    }
    case "anthropic": {
      const {role, stop_reason: reason} = response;
      if (role !== "assistant" || (reason !== "end_turn" && reason !== "stop_sequence" && reason !== "max_tokens")) return null;
      const text = textParts(response.content, part => property(part, "type") === "text");
      return text === null ? null : {text, partial: reason === "max_tokens"};
    }
    case "google": {
      const candidate = Array.isArray(response.candidates) ? response.candidates[0] : undefined;
      const reason = property(candidate, "finishReason");
      if (reason !== "STOP" && reason !== "MAX_TOKENS") return null;
      const text = textParts(property(property(candidate, "content"), "parts"), part => {
        const thought = property(part, "thought");
        return (thought === undefined || thought === false) && typeof property(part, "text") === "string";
      });
      return text === null ? null : {text, partial: reason === "MAX_TOKENS"};
    }
    case "deepseek":
    case "custom": {
      const choice = Array.isArray(response.choices) ? response.choices[0] : undefined;
      const reason = property(choice, "finish_reason");
      const message = property(choice, "message");
      const text = property(message, "content");
      if ((reason !== "stop" && reason !== "length") || property(message, "role") !== "assistant" || typeof text !== "string") return null;
      return {text, partial: reason === "length"};
    }
  }
}

export function readReply(provider: Provider, response: {body: JsonObject; truncated: boolean}): Reply | "invalidReply" | "patchControls" {
  const extracted = extractText(provider, response.body);
  if (!extracted) return "invalidReply";
  let answer = extracted.text.replace(/\r\n/gu, "\n");
  if (answer.includes("```diff") || answer.includes("```patch")) {
    if (answer.search(UNSAFE_REPLY) >= 0) return "patchControls";
  }
  answer = answer.replace(UNSAFE_REPLY, " ").trim();
  if (!answer) return "invalidReply";
  if (extracted.partial || response.truncated || utf8Bytes(answer) > ANSWER_BYTES) {
    const suffix = " …";
    const max = ANSWER_BYTES - utf8Bytes(suffix);
    let bytes = 0, end = 0;
    for (const character of answer) {
      bytes += utf8Bytes(character);
      if (bytes > max) break;
      end += character.length;
    }
    answer = answer.slice(0, end) + suffix;
  }
  const tokens = inputTokens(provider, response.body);
  return tokens === undefined ? {answer} : {answer, inputTokens: tokens};
}
