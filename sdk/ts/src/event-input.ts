/** Fields shared by event input, record selection and publication requests. */
import { boundedText, ownDataFields, safeInteger, shortIdentifier } from "./validation.js";

export type InputSelection = {
  id: number;
  revision: number;
  inputRevision: number;
  action: string;
  value: string;
};

export const inputFields = ["id", "revision", "inputRevision", "action", "value"] as const;

export function inputSelection(value: unknown): InputSelection | undefined {
  const fields = ownDataFields(value, inputFields);
  return fields && validInputSelection(fields) ? fields : undefined;
}

export function validInputSelection(value: Record<string, unknown>): value is InputSelection {
  return safeInteger(value.id) && safeInteger(value.revision) && safeInteger(value.inputRevision) &&
    shortIdentifier(value.action) && boundedText(value.value, 512);
}
