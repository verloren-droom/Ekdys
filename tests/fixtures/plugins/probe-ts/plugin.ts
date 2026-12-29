import { plugins, type PluginHandler } from "../../../../sdk/ts/dist/ekdys-sdk.js";

const echo: PluginHandler = input => ({ capability: "host.echo", payload: input });
plugins.register(echo);
