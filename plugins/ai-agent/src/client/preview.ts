import { workspace } from "./workspace.js";

const handle = workspace({
  catalog: () => ({models: ["preview-small", "preview-large"], more: false}),
  reply: (model, question) => ({answer: `${model.model} · ${question}`}),
});
Object.assign(globalThis, {handle});
