// Run every cleanup in the order listed, even when the operation or a prior cleanup failed.
export async function withCleanup(operation, ...cleanups) {
  await using stack = new AsyncDisposableStack();
  for (const cleanup of cleanups.toReversed()) stack.defer(cleanup);
  return await operation();
}

// Local CLI diagnostics only. Never dump arbitrary properties or attached payloads.
export function formatError(error) {
  const seen = new Set();
  function describe(current) {
    if (!(current instanceof Error)) return typeof current === "string" ? current : "Unknown error";
    if (seen.has(current)) return "[previous error]";
    seen.add(current);
    const lines = [current.stack || current.toString()];
    if (current.cause !== undefined) lines.push("Caused by " + describe(current.cause));
    if (current instanceof SuppressedError) {
      lines.push(describe(current.suppressed), "During cleanup " + describe(current.error));
    }
    if (current instanceof AggregateError) {
      for (const failure of current.errors) lines.push(describe(failure));
    }
    return lines.join("\n");
  }
  return describe(error);
}
