import type { TFunction } from "i18next";
import type { Diagnosis } from "./types";

type DiagnosisField = "title" | "reason" | "firstSuggestion" | "secondSuggestion";

/** One text of a diagnosis, with the mod, file or version it names. */
export function diagnosisText({ topic, finding }: Diagnosis, field: DiagnosisField, t: TFunction): string {
  return t(`library:diagnosis.${topic}.${field}`, { subject: finding?.subject, detail: finding?.detail, file: finding?.file });
}
