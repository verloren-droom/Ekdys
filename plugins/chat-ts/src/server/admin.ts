import type { DataInput, ManagementDirectory } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { adminView } from "./language.js";
import { manageGroup } from "./groups.js";
import { managePolicy, MODERATION } from "./moderation.js";
import { exact, identifier, invalid, reply, select, type Fields } from "./records.js";

export function manageChat(fields: Fields, record: DataInput["record"]) {
  switch (fields.operation) {
    case "describe": {
      const { locale } = fields;
      if (!exact(fields, "operation", "locale") || typeof locale !== "string" ||
          locale.length < 2 || locale.length > 3 || /[^a-z]/u.test(locale)) invalid();
      if (record === undefined) return select(MODERATION);
      return reply(adminView(locale));
    }
    case "account_list":
      if (!exact(fields, "operation")) invalid();
      return { dataVersion: 1, operation: "accounts" } satisfies ManagementDirectory;
    case "group_list": {
      const after = fields.value;
      const query = fields.query;
      if (!exact(fields, "operation", ...after === undefined ? [] : ["value"],
          ...query === undefined ? [] : ["query"]) ||
          (query !== undefined && (typeof query !== "string" || !/^[0-9a-f]{1,32}$/u.test(query)))) invalid();
      const prefix = "group:" + (query ?? "");
      if (after !== undefined && (typeof after !== "string" ||
          !/^group:[0-9a-f]{32}$/u.test(after) || !after.startsWith(prefix))) invalid();
      return { dataVersion: 1, operation: { keys: { prefix, after: after ?? null } } } satisfies ManagementDirectory;
    }
    case "group_status":
    case "group_disband": {
      if (!exact(fields, "operation", "value") || typeof fields.value !== "string") invalid();
      const id = fields.value.startsWith("group:") ? fields.value.slice(6) : fields.value;
      if (!identifier(id)) invalid();
      return manageGroup(id, fields.operation === "group_disband", record);
    }
    default:
      return managePolicy(fields, record);
  }
}
