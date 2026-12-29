import { withCleanup } from "./errors.mjs";

// Report bytes accepted by the current operation. Reading the last block is
// not success yet: a digest check, a write or a pipeline flush can still fail.
export function withProgress(label, total, run, { large = false, stream = process.stderr } = {}) {
  const tty = stream.isTTY;
  let next = performance.now() + 500;
  let shown = false;
  let bytes = 0;

  function render() {
    const percent = BigInt(bytes) * 100n / BigInt(total);
    stream.write(`${tty ? "\r" : ""}${label} ${percent}% (${bytes}/${total} B)${tty ? "" : "\n"}`);
    shown = true;
  }

  function advance(count) {
    bytes += count;
    if (bytes === total) return;
    const now = performance.now();
    // A large, fast pass should show useful progress instead of just its first header.
    if (now < next && (shown || !large || bytes < total / 4)) return;
    render();
    next = now + (tty ? 125 : 1000);
  }

  return withCleanup(async () => {
    const result = await run(advance);
    if (total && (large || shown || performance.now() >= next)) render();
    return result;
  }, () => {
    if (tty && shown) stream.write("\n");
  });
}
