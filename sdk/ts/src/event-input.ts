/** Fields shared by event input, record selection and publication requests. */
import { boundedText, safeInteger, shortIdentifier, validUnicode } from "./validation.js";

export type InputSelection = {
  id: number;
  revision: number;
  inputRevision: number;
  action: string;
  value: string;
};

export function validInputSelection(value: Record<string, unknown>): value is InputSelection {
  return safeInteger(value.id) && safeInteger(value.revision) && safeInteger(value.inputRevision) &&
    shortIdentifier(value.action) && boundedText(value.value, 512) && validUnicode(value.value);
}
