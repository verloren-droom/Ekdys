export type GroupRole = "owner" | "admin" | "member";
export type AssignableGroupRole = Exclude<GroupRole, "owner">;

export function isAssignableGroupRole(value: unknown): value is AssignableGroupRole {
  return value === "admin" || value === "member";
}

export function canManageMember(actor: GroupRole, target: GroupRole): boolean {
  return target !== "owner" && (actor === "owner" || actor === "admin" && target === "member");
}
