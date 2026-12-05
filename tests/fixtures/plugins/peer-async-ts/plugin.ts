/** Synthetic alternate implementation of dev.ekdys.peer for the isolated
 * continuation journey. The same identity does not admit a different hash.
 */
import { createPeerRequest, createWorkerPeerClient, validatePeerRequest, type WorkerPeerExchange, type PeerRequest } from "../../../../sdk/ts/dist/ekdys-sdk.js";
declare global { var handle: (input: unknown, exchange: WorkerPeerExchange) => Promise<PeerRequest>; }
globalThis.handle = async (input, exchange) => {
  const request = validatePeerRequest(input);
  const data = new Uint8Array(request.payloadHex.length / 2);
  for (let i = 0; i < data.length; i++) {
    const high = request.payloadHex.charCodeAt(i * 2), low = request.payloadHex.charCodeAt(i * 2 + 1);
    data[i] = ((high <= 57 ? high - 48 : high - 87) << 4) | (low <= 57 ? low - 48 : low - 87);
  }
  const result = await createWorkerPeerClient(exchange).exchange({
    mode: request.mode, peerSha256: request.peerSha256, scope: request.scope, data,
  });
  // Work after await proves the reply resumes this same isolated invocation.
  return createPeerRequest({ mode: request.mode, peerSha256: request.peerSha256, scope: request.scope, data: result.reverse() });
};
