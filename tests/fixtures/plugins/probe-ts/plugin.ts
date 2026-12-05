// A type expression keeps this file a script: no runtime import or export is emitted.
var handle: import("../../../../sdk/ts/dist/ekdys-sdk.js").PluginHandler;

globalThis.handle = (input) => ({
  capability: "host.echo",
  payload: input,
});
