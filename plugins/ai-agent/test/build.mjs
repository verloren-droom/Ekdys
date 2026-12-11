import { checkWorkspace } from "./workspace.mjs";

export function check({ script }) {
  checkWorkspace(script);
}
