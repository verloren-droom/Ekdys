function handle(input) {
  if (input.pluginApiVersion !== 1 ||
      input.selection.scope !== "api:dev.ekdys.chat-ts/conversation/1/group-overview") {
    throw new Error("unexpected_chat_group_overview_call");
  }
  if (input.result === undefined) return { apiRequest: true };
  const { name, role, count } = input.result;
  const parsed = Number(count);
  if (typeof name !== "string" || !["owner", "admin", "member"].includes(role) ||
      typeof count !== "string" || !Number.isInteger(parsed) || parsed < 0 ||
      parsed > 32 || String(parsed) !== count || Object.keys(input.result).length !== 3) {
    throw new Error("unexpected_chat_group_overview_result");
  }
  return { value: { name, role, count } };
}
