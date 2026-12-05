/** Trusted, optional Node client assembly. Give plugins only binding.exchange.
 * Node is not a plugin sandbox. Rust owns admission, approval, TLS and release.
 */
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { isAbsolute } from "node:path";
import { performance } from "node:perf_hooks";
import { validatePeerRequest, parsePeerResult } from "../../../sdk/ts/dist/ekdys-sdk.js";

const TIMEOUT = 15000, MAX_OUTPUT = 4096 + 65536 + 64;
const hash = bytes => createHash("sha256").update(bytes).digest("hex");
const hex = value => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const error = code => Object.assign(new Error(code), { code });
const refusal = new Set([
  "peer_identity_rejected", "peer_scope_mismatch", "peer_tls_rejected", "peer_material_invalid",
  "peer_revocation_invalid", "peer_revocation_reference_mismatch", "peer_revocation_reference_invalid",
  "peer_pairing_revoked", "peer_pairing_changed", "peer_pairing_hash_mismatch", "peer_pairing_busy",
  "peer_pairing_integrity", "peer_pairing_protection", "peer_pairing_unavailable", "peer_pairing_invalid",
  "peer_pairing_permissions", "peer_pairing_target_invalid", "peer_selection_mismatch",
  "peer_request_invalid", "peer_connect_failed", "peer_listen_failed", "peer_accept_failed",
  "peer_name_invalid", "peer_address_invalid", "peer_channel_required", "peer_protocol_rejected",
  "peer_cancelled", "peer_deadline_exceeded", "permission_denied", "capability_undeclared",
  "plugin_disabled", "authorization_locked", "stale_ticket", "capability_changed",
  "dependency_unavailable", "policy_denied", "interaction_required", "peer_cleanup_failed",
  "peer_pairing_cleanup_failed",
  "peer_device_reference_invalid", "peer_device_proof_invalid", "peer_device_certificate_mismatch",
  "peer_device_required", "peer_device_mismatch", "peer_device_rollback",
]);
function address(value, listen) {
  if (typeof value !== "string") throw error("peer_binding_invalid");
  const match = /^(\d+)\.(\d+)\.(\d+)\.(\d+):(\d+)$/.exec(value);
  const parts = match?.slice(1).map(Number);
  if (!parts || parts.some((v, i) => !Number.isSafeInteger(v) || v > (i < 4 ? 255 : 65535))
    || parts.slice(0, 4).every(v => v === 0) || parts[0] >= 224 && parts[0] <= 239
    || parts.slice(0, 4).every(v => v === 255)
    || !listen && parts[4] === 0) throw error("peer_binding_invalid");
  const canonical = `${parts.slice(0, 4).join(".")}:${parts[4]}`;
  if (canonical !== value) throw error("peer_binding_invalid");
  return parts;
}
function exact(value, fields) {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    && Object.keys(value).length === fields.length && fields.every(k => Object.hasOwn(value, k));
}
function selectedDevice(value) {
  if (value === null || value === undefined) return null;
  const keys = ["publicKey", "certificateRevision"];
  if (!exact(value, keys)) throw error("peer_binding_invalid");
  const fields = Object.getOwnPropertyDescriptors(value);
  if (keys.some(k => !Object.hasOwn(fields[k], "value"))) throw error("peer_binding_invalid");
  const publicKey = fields.publicKey.value, certificateRevision = fields.certificateRevision.value;
  if (!hex(publicKey) || /^0+$/.test(publicKey) || typeof certificateRevision !== "string"
    || !/^[1-9][0-9]{0,19}$/.test(certificateRevision)
    || BigInt(certificateRevision) > 18446744073709551615n) throw error("peer_binding_invalid");
  return Object.freeze({publicKey, certificateRevision});
}

/** One original selected operation. Material/record keys are copied into owned
 * clearing buffers. close() also clears an unused binding and stops an active
 * call. No CLI path, credential, approval callback or challenge reaches plugins.
 * approve must be trusted UI; only the literal true means approval.
 */
export function createPeerBinding(options) {
  const {
    cli, packageDir, plugin, packageSha256, mode, address: target, serverName = null,
    peerSha256, crlSha256, scope, approve, onReady, timeoutMs = TIMEOUT,
  } = options;
  if (![cli, packageDir].every(v => typeof v === "string" && isAbsolute(v))
    || typeof plugin !== "string" || !/^[a-z][a-z0-9-]*(?:\.[a-z][a-z0-9-]*)+$/.test(plugin)
    || ![packageSha256, peerSha256, crlSha256].every(hex)
    || !["listen", "connect"].includes(mode) || (mode === "listen" ? serverName !== null : typeof serverName !== "string" || !serverName)
    || !Number.isSafeInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > TIMEOUT
    || (approve !== undefined && typeof approve !== "function")
    || (onReady !== undefined && typeof onReady !== "function")) throw error("peer_binding_invalid");
  const endpoint = address(target, mode === "listen");
  const device = selectedDevice(options.device);
  if (device && !options.record) throw error("peer_binding_invalid");
  // The public validator gives the same bounded canonical peer/scope shape.
  validatePeerRequest({ peerVersion: 1, mode, peerSha256, scope, payloadHex: "" });
  const secrets = [];
  function copy(value, max) {
    if (!(value instanceof Uint8Array) || !value.byteLength || value.byteLength > max) throw error("peer_binding_invalid");
    const buffer = Buffer.from(value);
    secrets.push(buffer);
    return buffer;
  }
  let fields, record;
  try {
    if (options.material && !options.record) {
      const { roots, crls, chain, key } = options.material;
      fields = [copy(roots, 65536), copy(crls, 65536), copy(chain, 32768), copy(key, 16384)];
      if (hash(fields[1]) !== crlSha256) throw error("peer_revocation_reference_mismatch");
    } else if (options.record && !options.material) {
      const { path, profile, sha256, key } = options.record;
      if (typeof path !== "string" || !isAbsolute(path) || !hex(profile) || /^0+$/.test(profile) || !hex(sha256)) throw error("peer_binding_invalid");
      const root = copy(key, 32);
      if (root.length !== 32 || root.every(v => v === 0)) throw error("peer_binding_invalid");
      record = { path, profile, sha256, root };
    } else throw error("peer_binding_invalid");
  } catch (e) { secrets.forEach(b => b.fill(0)); throw e; }

  let consumed = false, closed = false, stopActive, active;
  const clear = () => secrets.forEach(b => b.fill(0));
  async function run(request, signal) {
    const started = performance.now();
    const remaining = () => Math.max(0, timeoutMs - (performance.now() - started));
    const wire = Buffer.from(JSON.stringify(request));
    const body = Buffer.from(request.payloadHex, "hex");
    const bodyHash = hash(body), bodyBytes = body.length;
    body.fill(0);
    let child, done = false, stopped, timer, stderr = "", output, approved = false;
    let rejectStop;
    const stopping = new Promise((_, reject) => { rejectStop = reject; });
    void stopping.catch(() => {});
    function check() {
      // A synchronous callback may delay timers. Never accept its late true
      // merely because the timeout callback has not run yet.
      if (!stopped && (remaining() <= 0 || signal?.aborted || closed)) stop("peer_exchange_unknown");
      if (stopped) throw stopped;
    }
    function stop(code) {
      if (stopped) return;
      stopped = error(code);
      child?.stdin.destroy();
      child?.stdout.destroy();
      rejectStop(stopped);
    }
    stopActive = () => stop(child ? "peer_exchange_unknown" : "peer_cancelled");
    const abort = () => stopActive();
    const args = ["p2p", record ? "paired-sdk" : "sdk", packageDir, mode, target];
    if (record) args.push(record.path, record.profile, record.sha256);
    else {
      if (mode === "connect") args.push(serverName);
      args.push(peerSha256, crlSha256, scope);
    }
    let exited;
    try {
      if (closed || signal?.aborted) return { error: "peer_cancelled" };
      if (!approve) return { error: "interaction_required" };
      child = spawn(cli, args, { cwd: "/", env: {}, stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
      exited = new Promise(resolve => {
        child.once("close", (code, signal) => { done = true; resolve({ code, signal }); });
        child.once("error", () => stop("peer_exchange_unknown"));
      });
      child.stdin.on("error", () => stop("peer_exchange_unknown"));
      child.stderr.on("data", bytes => {
        if (stderr.length + bytes.length > 128) stop("peer_exchange_unknown");
        else stderr += bytes.toString("ascii");
      });
      child.stderr.on("error", () => stop("peer_exchange_unknown"));
      output = reader(child.stdout, stop);
      timer = setTimeout(() => {
        stop("peer_exchange_unknown");
        if (!done) child.kill("SIGKILL");
      }, remaining());
      signal?.addEventListener("abort", abort, { once: true });
      if (signal?.aborted) abort();
      async function write(bytes) {
        check();
        await new Promise((resolve, reject) => child.stdin.write(bytes, e => e ? reject(error("peer_exchange_unknown")) : resolve()));
        check();
      }
      const protocol = (async () => {
        if (record) {
          await write(record.root);
          const header = Buffer.alloc(4); header.writeUInt32BE(wire.length);
          await write(header); await write(wire);
        } else {
          const header = Buffer.alloc(20);
          [...fields, wire].forEach((b, i) => header.writeUInt32BE(b.length, 4 * i));
          await write(header);
          for (const b of fields) await write(b);
          await write(wire);
        }
        // No retry is allowed. Once private writes complete, this owner no
        // longer needs its material/root or encoded-request copies.
        clear(); wire.fill(0);
        // An early EOF is interpreted only after observing the real CLI exit.
        const descriptionBytes = await output.frame(4, 4096);
        const description = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(descriptionBytes));
        const expected = { plugin, packageSha256, mode, address: target, serverName, peerSha256, scope, crlSha256, account: null, bytes: bodyBytes, payloadSha256: bodyHash };
        if (!exact(description, [...Object.keys(expected), "purpose", "device"])
          || typeof description.purpose !== "string" || !description.purpose
          || !descriptionBytes.equals(Buffer.from(JSON.stringify(description)))
          || Object.entries(expected).some(([k, v]) => description[k] !== v)) throw error("peer_exchange_unknown");
        const actualDevice = selectedDevice(description.device);
        if (actualDevice?.publicKey !== device?.publicKey || actualDevice?.certificateRevision !== device?.certificateRevision) throw error("peer_exchange_unknown");
        if (description.device) Object.freeze(description.device);
        const challenge = await output.read(32);
        const allowed = await approve(Object.freeze(description));
        check();
        if (allowed !== true) throw error("permission_denied");
        approved = true;
        await write(challenge);
        const ready = await output.read(7);
        if (ready[0] !== 2 || endpoint.slice(0, 4).some((v, i) => ready[1 + i] !== v)
          || !ready.readUInt16BE(5) || endpoint[4] && ready.readUInt16BE(5) !== endpoint[4]) throw error("peer_exchange_unknown");
        check();
        if (onReady) await onReady(Object.freeze({ address: `${endpoint.slice(0, 4).join(".")}:${ready.readUInt16BE(5)}` }));
        check();
        const bytes = await output.frame(5, 65536);
        const result = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
        // The adapter checks framing; SDK independently checks its boundary.
        parsePeerResult(result, request).fill(0);
        await output.end();
        const status = await exited;
        check();
        if (status.code !== 0 || status.signal || stderr) throw error("peer_exchange_unknown");
        return { result };
      })();
      return await Promise.race([protocol, stopping]);
    } catch (e) {
      // A static CLI refusal is accepted only after clean output EOF, no result
      // and nonzero process exit. Partial result/transport loss remains unknown.
      if (!stopped && output?.eof && !output.resultStarted) {
        const status = await exited;
        const code = stderr.endsWith("\n") ? stderr.slice(0, -1) : "";
        if (status.code !== 0 && !status.signal && refusal.has(code)) return { error: code };
      }
      return { error: !approved && ["permission_denied", "interaction_required", "peer_cancelled"].includes(e?.code) ? e.code : "peer_exchange_unknown" };
    } finally {
      try {
        signal?.removeEventListener("abort", abort);
        clearTimeout(timer);
        child?.stdin.destroy(); child?.stdout.destroy(); child?.stderr.destroy();
        if (child && !done) {
          // Event-driven cleanup, bounded by the remaining operation budget.
          let cleanupTimer;
          try {
            await Promise.race([exited, new Promise(resolve => {
              cleanupTimer = setTimeout(() => { if (!done) child.kill("SIGKILL"); resolve(); }, Math.min(1000, remaining()));
            })]);
            if (!done) {
              child.kill("SIGKILL");
              await exited;
            }
          } finally { clearTimeout(cleanupTimer); }
        }
      } finally { output?.clear(); wire.fill(0); clear(); stopActive = undefined; }
    }
  }
  return Object.freeze({
    async exchange(input, signal) {
      if (closed || consumed) return { error: "peer_binding_consumed" };
      let request;
      try { request = Object.freeze(validatePeerRequest(input)); }
      catch { return { error: "peer_request_invalid" }; }
      if (request.mode !== mode || request.peerSha256 !== peerSha256 || request.scope !== scope) return { error: "peer_selection_mismatch" };
      consumed = true;
      active = run(request, signal);
      return await active;
    },
    async close() { closed = true; stopActive?.(); if (active) await active; clear(); },
  });
}

// One bounded output allocation; exact reads borrow it until final clearing.
function reader(stream, stop) {
  const bytes = Buffer.alloc(MAX_OUTPUT);
  let used = 0, offset = 0, eof = false, wake, resultOffset = Infinity;
  stream.on("data", chunk => {
    try {
      if (chunk.length > bytes.length - used) { stop("peer_exchange_unknown"); return; }
      bytes.set(chunk, used); used += chunk.length; wake?.();
    } finally { chunk.fill(0); }
  });
  stream.on("end", () => { eof = true; wake?.(); });
  stream.on("error", () => { stop("peer_exchange_unknown"); });
  async function changed() { await new Promise(resolve => { wake = resolve; }); wake = undefined; }
  async function read(length) {
    while (used - offset < length) {
      if (eof) throw error("peer_exchange_unknown");
      await changed();
    }
    const value = bytes.subarray(offset, offset + length); offset += length; return value;
  }
  return {
    read,
    get eof() { return eof; },
    get resultStarted() { return used > resultOffset; },
    async frame(tag, limit) {
      if (tag === 5) resultOffset = offset;
      const header = await read(5);
      const length = header.readUInt32BE(1);
      if (header[0] !== tag || !length || length > limit) throw error("peer_exchange_unknown");
      return await read(length);
    },
    async end() { while (!eof) await changed(); if (offset !== used) throw error("peer_exchange_unknown"); },
    clear() { bytes.fill(0); },
  };
}
