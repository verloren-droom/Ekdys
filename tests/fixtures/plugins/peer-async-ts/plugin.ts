/** Synthetic alternate implementation of dev.ekdys.peer for the isolated
 * continuation journey. The same identity does not admit a different hash.
 */
import { peers, plugins, type WorkerPeerExchange } from "../../../../sdk/ts/dist/ekdys-sdk.js";
plugins.register(async (input: unknown, exchange: WorkerPeerExchange) => {
  const options = peers.decodeRequest(input);
  const result = await peers.bindWorker(exchange).exchange(options);
  // Work after await proves the reply resumes this same isolated invocation.
  return peers.request({ ...options, data: result.reverse() });
});
