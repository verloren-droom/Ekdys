function handle(input) {
  if (input.pluginApiVersion !== 1 ||
      input.selection.scope !== "api:dev.ekdys.chat-ts/conversation/1/unread-by-key") {
    throw new Error("unexpected_chat_unread_by_key_call");
  }
  if (input.result === undefined) return { apiRequest: true };
  const { count } = input.result;
  const parsed = Number(count);
  if (typeof count !== "string" || !Number.isInteger(parsed) || parsed < 0 ||
      parsed > 32 || String(parsed) !== count || Object.keys(input.result).length !== 1) {
    throw new Error("unexpected_chat_unread_by_key_result");
  }
  return { value: { count } };
}
