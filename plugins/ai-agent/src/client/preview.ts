import { widgets } from "@ekdys/plugin-sdk";
import { workspace } from "./workspace.js";

widgets.register(workspace({
  catalog: () => ({models: ["preview-small", "preview-large"], more: false}),
  reply: (model, question) => ({answer: `${model.model} · ${question}`}),
}));
