import type { TFunction } from "i18next";
import { errorText } from "../../lib/formatters";
import { normalizeError } from "../../lib/errors";
import type { Account } from "../../lib/launcher";

export function accountErrorCodeText(code: string, t: TFunction, params?: Record<string, unknown>): string {
  return t(`accounts:errors.${code}`, {
    ...params,
    defaultValue: errorText(code, t, params),
  });
}

export function accountErrorText(cause: unknown, t: TFunction): string {
  const { code, params } = normalizeError(cause);
  return accountErrorCodeText(code, t, params);
}

/**
 * A session is unverified after a failed refresh in this visit, or when the
 * Microsoft token expiry has already passed. The launcher does not persist a
 * session-health flag, so these two live signals are the whole state.
 */
export function accountSessionUnverified(account: Account, unverified: ReadonlySet<string>): boolean {
  if (unverified.has(account.id)) return true;
  return account.type === "microsoft"
    && account.expiresAt != null
    && account.expiresAt * 1000 <= Date.now();
}
