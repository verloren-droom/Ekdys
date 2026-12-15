import { checkPreview, checkWorkspace } from "./workspace.mjs";

export async function check({ script, preview }) {
  checkWorkspace(script);
  checkPreview(await preview());
}
