import { spawnSync } from "node:child_process";

export function runPython(args, options) {
  const explicit = process.env.EKDYS_PYTHON;
  const launchers = explicit ? [[explicit]] : process.platform === "win32" ? [["py", "-3"], ["python"]] : [["python3"]];
  for (const [program, ...flags] of launchers) {
    const result = spawnSync(program, [...flags, ...args], {
      windowsHide: true, stdio: ["pipe", "pipe", "inherit"], ...options,
    });
    if (result.error?.code === "ENOENT") continue;
    if (result.error) throw result.error;
    if (result.status !== 0) throw new Error("Plugin tool failed to run Python.");
    return result.stdout;
  }
  throw new Error("Plugin tools require Python 3.11 or later.");
}
