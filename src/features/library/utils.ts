import type { TFunction } from "i18next";
export { errorText, loaderDisplayName, sizeText, loaderText } from "../../lib/formatters";

export function noticeText(code: string, t: TFunction, params?: Record<string, unknown>): string {
  return t(`library:notice.${code}`, params);
}

/**
 * One playtime wording for the card, the overview and the compare sheet: whole
 * minutes below an hour, hours and minutes above it, and zero as zero minutes.
 */
export function formatPlaytime(seconds: number, t: TFunction): string {
  const totalMinutes = seconds > 0 ? Math.max(1, Math.round(seconds / 60)) : 0;
  if (totalMinutes < 60) {
    return t("library:minutes", { count: totalMinutes });
  }
  return t("library:playtimeHoursMinutes", {
    hours: Math.floor(totalMinutes / 60),
    minutes: totalMinutes % 60,
  });
}
