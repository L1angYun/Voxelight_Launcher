import type { TFunction } from "i18next";
export { errorText, loaderDisplayName, sizeText, loaderText } from "../../lib/formatters";

export function noticeText(code: string, t: TFunction, params?: Record<string, unknown>): string {
  return t(`library:notice.${code}`, params);
}
