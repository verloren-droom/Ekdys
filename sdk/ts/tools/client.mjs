import { spawnSync } from "node:child_process";
import { constants } from "node:fs";
import { access, readFile, realpath, stat } from "node:fs/promises";
import { delimiter, dirname, isAbsolute, join } from "node:path";
import { runPython } from "./python.mjs";

export const previewProtocol = "ekdys-preview-v2";
const mac = process.platform === "darwin";
const windows = process.platform === "win32";
const entry = mac ? "Contents/MacOS/Ekdys" : windows ? "Ekdys.exe" : "Ekdys";
const applicationId = "com.benfach.ekdys.client";

function registeredLocations() {
  if (mac) {
    const query = 'ObjC.import("AppKit"); JSON.stringify(ObjC.unwrap($.NSWorkspace.sharedWorkspace.' +
      `URLsForApplicationsWithBundleIdentifier("${applicationId}")).map(url => ObjC.unwrap(url.path)))`;
    const result = spawnSync("/usr/bin/osascript", ["-l", "JavaScript", "-e", query],
      { encoding: "utf8", timeout: 2000 });
    if (result.status === 0) return JSON.parse(result.stdout);
  }
  if (windows) {
    const key = `Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\${entry}`;
    const query = `import sys, winreg
try:
    path = winreg.QueryValue(winreg.HKEY_CURRENT_USER, sys.argv[1])
except FileNotFoundError:
    path = ""
sys.stdout.buffer.write(path.encode("utf-8"))`;
    const path = runPython(["-I", "-S", "-c", query, key], { timeout: 2000 });
    return [path.toString("utf8")];
  }
  return [];
}

function* locations(buildDirectory) {
  if (buildDirectory) {
    for (const mode of ["Debug", "Release"]) {
      if (mac) yield join(buildDirectory, "macos/Build/Products", mode, "Ekdys.app");
      else if (windows) yield join(buildDirectory, "windows", process.arch, "runner", mode);
      else yield join(buildDirectory, "linux", process.arch, mode.toLowerCase(), "bundle");
    }
  }
  if (mac || windows) {
    yield* registeredLocations();
  } else if (process.platform === "linux") {
    for (const folder of (process.env.PATH ?? "").split(delimiter)) {
      if (isAbsolute(folder) && !folder.endsWith("/node_modules/.bin")) yield join(folder, entry);
    }
  }
}

export async function findClient(buildDirectory) {
  const selected = process.env.EKDYS_CLIENT;
  if (selected && !isAbsolute(selected)) throw new Error("EKDYS_CLIENT must be an absolute path.");
  const checked = new Set();
  let incompatible;
  for (const location of selected ? [selected] : locations(buildDirectory)) {
    if (!isAbsolute(location) || checked.has(location)) continue;
    checked.add(location);
    try {
      const file = (await stat(location)).isDirectory() ? join(location, entry) : location;
      const executable = await realpath(file);
      await access(executable, constants.X_OK);
      if (!(await stat(executable)).isFile()) continue;
      if (selected) return executable;
      // Check the small build record before launching any application.
      incompatible = executable;
      const assets = mac ? "../Frameworks/App.framework/Resources" : "data";
      const info = join(dirname(executable), assets, "flutter_assets/assets/build-info.json");
      const metadata = await stat(info);
      if (!metadata.isFile() || metadata.size > 16384) continue;
      const { client } = JSON.parse(await readFile(info, "utf8"));
      if (client?.pluginPreview === previewProtocol) return executable;
    } catch (error) {
      if (!(error instanceof SyntaxError) && !["ENOENT", "ENOTDIR", "EACCES", "ELOOP"].includes(error.code)) throw error;
    }
  }
  if (selected) throw new Error(`Cannot run EKDYS_CLIENT at ${selected}. Check the application path and permissions.`);
  if (incompatible) throw new Error(`Update or rebuild Ekdys for plugin preview. Incompatible client: ${incompatible}.`);
  throw new Error("Install the Ekdys desktop client or set EKDYS_CLIENT to its absolute path.");
}
