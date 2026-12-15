import type { WidgetHandler } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { catalogRequest, modelRequest, readCatalog, readReply, readResponse } from "./providers.js";
import { workspace } from "./workspace.js";

const offline = workspace(null);
const online = workspace({
  requests: {catalog: catalogRequest, model: modelRequest},
  catalog: readCatalog,
  reply(model, _question, result) {
    const response = readResponse(result);
    return response && readReply(model.provider, response);
  },
});

const handle: WidgetHandler = input =>
  input.granted.includes("client.https.request") ? online(input) : offline(input);
Object.assign(globalThis, {handle});
