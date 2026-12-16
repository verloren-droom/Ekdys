// Keep development dependencies and workspace scripts out of the installed SDK.
import { randomUUID } from "node:crypto";
import { mkdir, readFile, rename, rm } from "node:fs/promises";
import { join, posix, resolve } from "node:path";
import { parseArgs } from "node:util";
import { writeArchive } from "./archive.mjs";

const { values } = parseArgs({ options: { output: { type: "string" } } });
const output = values.output ? resolve(process.env.INIT_CWD ?? ".", values.output) : resolve(".build");
const { scripts, devDependencies, ...metadata } = JSON.parse(await readFile("package.json", "utf8"));
const files = {
  "package/package.json": Buffer.from(JSON.stringify(metadata, null, 2) + "\n"),
  "package/README.md": await readFile("README.md"),
  "package/LICENSE": await readFile("../../LICENSE"),
};
for (const path of metadata.files) files[`package/${path}`] = await readFile(path);
const command = metadata.bin["ekdys-plugin"];
const filename = metadata.name.replace(/^@/, "").replace("/", "-") + `-${metadata.version}.tgz`;
const temporary = join(output, `.${randomUUID()}.tgz`);
await mkdir(output, { recursive: true });
try {
  await writeArchive(temporary, files, posix.join("package", command));
  await rename(temporary, join(output, filename));
  console.log(join(output, filename));
} finally {
  await rm(temporary, { force: true });
}
