import { spawn } from "node:child_process";
import { addAbortListener } from "node:events";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join, normalize, sep } from "node:path";
import { createInterface } from "node:readline";
import sdk from "../tsconfig.json" with { type: "json" };
import { withCleanup } from "./errors.mjs";
import { projectTargets } from "./project.mjs";
import { fileInfo } from "./files.mjs";

// The SDK, fixture builds and plugin checks use the same workspace or installed compiler.
export async function compile(config, { cwd = dirname(config), args = [], onInputs, signal } = {}) {
  // The TypeScript 7 launcher can spawn a grandchild on Windows. Own the
  // native compiler directly so cancelling a preview also stops its work.
  const { default: getExePath } = await import(new URL("lib/getExePath.js", import.meta.resolve("typescript/package.json")));
  signal?.throwIfAborted();
  const options = ["--project", config, ...args];
  if (onInputs) options.push("--listFiles");
  const child = spawn(getExePath(), options, {
    cwd, stdio: ["ignore", onInputs ? "pipe" : process.stderr, process.stderr], windowsHide: true,
  });
  using cancel = signal && addAbortListener(signal, () => child.kill());
  // An error or exit can precede close. Drain the pipe and reap the process
  // before releasing its temporary config or starting the next preview.
  let failure;
  child.on("error", error => { failure = error; });
  const closed = new Promise(resolve => child.once("close", resolve));
  let sources;
  try {
    if (child.stdout) sources = await compilerFiles(child.stdout);
  } catch (error) {
    child.kill();
    throw error;
  } finally {
    await closed;
  }
  if (failure) throw failure;
  signal?.throwIfAborted();
  if (sources) onInputs(sources);
  if (child.exitCode !== 0) throw new Error(`TypeScript failed in ${cwd} (${child.signalCode ?? child.exitCode}).`);
}

// Scope the project to the selected entries and their imports. Do not include
// another target, old output, or files picked up by a parent's tsconfig.
export async function checkTypes(project, inputs, { onInputs, signal } = {}) {
  const config = join(project, "tsconfig.json");
  const custom = await fileInfo(config);
  const directory = await mkdtemp(join(tmpdir(), "ekdys-check-"));
  return withCleanup(async () => {
    const path = join(directory, "tsconfig.json");
    const { target, module, moduleResolution, strict, noFallthroughCasesInSwitch } = sdk.compilerOptions;
    const defaults = {
      target, module, moduleResolution, strict, noFallthroughCasesInSwitch,
      moduleDetection: "force", noImplicitReturns: true, noUnusedLocals: true,
      allowUnreachableCode: false, allowImportingTsExtensions: true, skipLibCheck: true,
    };
    // Plain JS needs no parameter annotations. Keep implicit-any diagnostics
    // for TS in mixed projects, and respect an explicit project configuration.
    const groups = custom ? [inputs] : Object.values(Object.groupBy(inputs, file => file.endsWith(".js")));
    for (const files of groups) {
      const directories = new Set(files.map(file => dirname(file)));
      const exclude = projectTargets.map(name => {
        const directory = join(project, "src", name);
        return directories.has(directory) ? join(directory, "resources") : directory;
      });
      await writeFile(path, JSON.stringify({
        extends: custom ? config : undefined,
        files,
        include: [join(project, "*.d.ts"), join(project, "src", "**", "*.d.ts")],
        exclude,
        compilerOptions: {
          ...(custom ? {} : { ...defaults, noImplicitAny: !files[0].endsWith(".js") }),
          // An inherited outDir makes tsc infer rootDir from the temporary overlay.
          outDir: null, declarationDir: null, tsBuildInfoFile: null, emitDeclarationOnly: false,
          noEmit: true, noCheck: false, allowJs: true, checkJs: true, composite: false, incremental: false,
        },
      }));
      await compile(path, { cwd: project, args: ["--pretty", "false"], onInputs, signal });
    }
  }, () => rm(directory, { recursive: true, force: true }));
}

// Type-only imports disappear before bundling. Watch them too, so fixing a
// declaration outside src/ revives a failed preview without restarting dev.
async function compilerFiles(output) {
  const files = [];
  for await (const line of createInterface({ input: output })) {
    if (isAbsolute(line) && /\.(?:[cm]?[jt]sx?|json)$/i.test(line)) {
      const file = normalize(line);
      if (!file.includes(sep + "node_modules" + sep)) files.push(file);
    } else {
      console.error(line);
    }
  }
  return files;
}
