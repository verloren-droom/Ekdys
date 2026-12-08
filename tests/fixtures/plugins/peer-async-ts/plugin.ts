/** Synthetic alternate implementation of dev.ekdys.peer for the isolated
 * continuation journey. The same identity does not admit a different hash.
 */
import { createPeerRequest, createWorkerPeerClient, decodePeerRequest, type WorkerPeerExchange, type PeerRequest } from "../../../../sdk/ts/dist/ekdys-sdk.js";
declare global { var handle: (input: unknown, exchange: WorkerPeerExchange) => Promise<PeerRequest>; }
globalThis.handle = async (input, exchange) => {
  const options = decodePeerRequest(input);
  const result = await createWorkerPeerClient(exchange).exchange(options);
  // Work after await proves the reply resumes this same isolated invocation.
  return createPeerRequest({ ...options, data: result.reverse() });
};
