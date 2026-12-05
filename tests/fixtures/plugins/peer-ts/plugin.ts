/** Synthetic client request generator, executed in a fresh worker/VM.
 * Build with build:fixtures; p2p plugin uses the exact admitted script.
 * It validates and proposes one exchange, with no network or grant API.
 * Rust still binds the calling plugin and asks the local controller to approve
 * the actual peer, purpose and proposed body before creating network resources.
 */
import { validatePeerRequest, type PeerRequest } from "../../../../sdk/ts/dist/ekdys-sdk.js";

declare global { var handle: (input: unknown) => PeerRequest; }
globalThis.handle = (input: unknown) => validatePeerRequest(input);
