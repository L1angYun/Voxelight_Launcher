import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus, RefreshCw, Trash2, UserRound } from "lucide-react";
import { command, type Account } from "../../lib/launcher";
import { normalizeError } from "../../lib/errors";
import type { useAccountSkin } from "../../lib/accountSkin";
import { PlayerAvatar } from "../../components/PlayerAvatar";
import { Button, IconButton } from "../../components/ui/Button";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { EmptyState } from "../../components/ui/Feedback";
import { Notice } from "../../components/ui/Notice";
import { Collapse } from "../../components/ui/Collapse";
import { Rail, RailList } from "../../components/ui/Workspace";
import { SectionHeading } from "../../components/ui/SectionHeading";
import { StatusMark } from "../../components/ui/StatusMark";
import { ICON } from "../../design/icons";
import { accountErrorText, accountSessionUnverified } from "./utils";

const SESSION_NEUTRAL_FAILURES = new Set(["auth.rateLimited", "auth.sessionChanged"]);
/** The rail avatar keeps the shared 32 px tier (`--glyph-md`). */
const ACCOUNT_AVATAR_SIZE = 32;

export function AccountList({
  accounts,
  activeAccount,
  accountAppearance,
  unverified,
  onSessionChecked,
  onChanged,
  onAdd,
}: {
  accounts: Account[];
  activeAccount?: Account;
  accountAppearance: ReturnType<typeof useAccountSkin>;
  /** Accounts whose last session refresh failed; the page owns it so a new sign-in can clear it. */
  unverified: ReadonlySet<string>;
  onSessionChecked: (accountId: string, failed: boolean) => void;
  onChanged: () => Promise<void>;
  onAdd: () => void;
}) {
  const { t } = useTranslation();
  const confirm = useConfirm();
  const listId = useId();
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  function rowStatus(account: Account, selected: boolean): "sessionUnverified" | "profileUnavailable" | undefined {
    if (accountSessionUnverified(account, unverified)) return "sessionUnverified";
    const online = account.type === "microsoft" || account.type === "authlib";
    if (selected && online && !accountAppearance.loading && accountAppearance.error) return "profileUnavailable";
    return undefined;
  }

  async function perform(account: Account, action: "select" | "refresh" | "remove") {
    if (busy) return;
    setBusy(`${action}-${account.id}`);
    setError("");
    setNotice("");
    try {
      const commandName = action === "select"
        ? "select_account"
        : action === "refresh"
          ? "refresh_account"
          : "remove_account";
      await command(commandName, { accountId: account.id });
      if (action !== "select") onSessionChecked(account.id, false);
      try {
        await onChanged();
      } catch (cause) {
        setError(accountErrorText(cause, t));
        return;
      }
      if (action === "refresh") setNotice(t("accounts:notice.sessionRefreshed", { name: account.username }));
    } catch (cause) {
      const failure = normalizeError(cause);
      // A rate limit or a replaced session says nothing about this account's credentials.
      if (action === "refresh" && !SESSION_NEUTRAL_FAILURES.has(failure.code)) onSessionChecked(account.id, true);
      if (action === "remove" && failure.code === "auth.credentialCleanupPending") {
        // The profile is already gone; keep the cleanup warning visible after refreshing.
        await onChanged().catch(() => {});
      }
      setError(accountErrorText(cause, t));
    } finally {
      setBusy("");
    }
  }

  async function remove(account: Account) {
    if (busy) return;
    const confirmed = await confirm(
      t("accounts:actions.remove", { name: account.username }),
      {
        tone: "danger",
        title: t("accounts:confirmRemoveTitle", { name: account.username }),
        confirmLabel: t("accounts:confirmRemoveAction"),
      },
    );
    if (!confirmed) return;
    removedIndex.current = accounts.findIndex((item) => item.id === account.id);
    await perform(account, "remove");
    setRemovals((count) => count + 1);
  }

  // The button that asked for the removal leaves with its row.
  const removedIndex = useRef(-1);
  const [removals, setRemovals] = useState(0);
  useEffect(() => {
    const index = removedIndex.current;
    removedIndex.current = -1;
    if (index < 0 || (document.activeElement && document.activeElement !== document.body)) return;
    const rail = document.getElementById(`${listId}-rail`);
    const rows = rail?.querySelectorAll<HTMLElement>(".vx-account-choice");
    (rows?.[Math.min(index, rows.length - 1)] ?? rail?.querySelector<HTMLElement>("button"))?.focus();
  }, [listId, removals]);

  return (
    <Rail id={`${listId}-rail`} className="vx-account-list vx-accounts-rail" label={t("accounts:listTitle")}>
      <div className="vx-accounts-head">
        <SectionHeading
          title={t("accounts:listTitle")}
          count={accounts.length}
          actions={accounts.length ? (
            <Button
              variant="secondary"
              size="sm"
              icon={<Plus size={ICON.sm} />}
              aria-label={t("accounts:addAccount")}
              onClick={onAdd}
            >
              {t("accounts:addShort")}
            </Button>
          ) : undefined}
        />
      </div>

      {accounts.length ? (
        <RailList label={t("accounts:listTitle")} className="vx-account-rail-list">
          {accounts.map((account) => {
            const selected = activeAccount?.id === account.id;
            const online = account.type !== "offline";
            const status = rowStatus(account, selected);
            const warningId = status ? `${listId}-status-${account.id}` : undefined;
            const rowBusy = busy.endsWith(`-${account.id}`);
            const accountType = t(`accounts:type.${account.type}`, { defaultValue: t("accounts:type.unknown") });
            return (
              <div
                className="vx-rail-list__item vx-account-row"
                key={account.id}
                data-selected={selected || undefined}
                data-status={status}
                data-busy={rowBusy || undefined}
              >
                <button
                  className="vx-rail-list__button vx-account-choice"
                  type="button"
                  role="option"
                  aria-selected={selected}
                  aria-current={selected ? "true" : undefined}
                  aria-label={t(selected ? "accounts:actions.current" : "accounts:actions.select", { name: account.username })}
                  aria-describedby={warningId}
                  onClick={() => { if (!selected) void perform(account, "select"); }}
                >
                  <span className="vx-rail-list__icon vx-account-row__avatar" aria-hidden="true">
                    <PlayerAvatar
                      skinUrl={selected ? accountAppearance.skinUrl : account.skinUrl}
                      username={account.username}
                      size={ACCOUNT_AVATAR_SIZE}
                    />
                  </span>
                  <span className="vx-rail-list__text">
                    <span className="vx-rail-list__title" title={account.username}>{account.username}</span>
                    <span
                      id={warningId}
                      className={`vx-rail-list__meta vx-account-row__meta${status ? " vx-account-row__warning" : ""}`}
                    >
                      {status ? (
                        <>
                          <StatusMark state="warn" size="sm" />
                          <span>{t(`accounts:status.${status}`)}</span>
                        </>
                      ) : (
                        <>
                          {rowBusy ? <StatusMark state="busy" size="sm" /> : null}
                          <span>{accountType}</span>
                        </>
                      )}
                    </span>
                  </span>
                </button>
                <div className="vx-rail-list__actions vx-account-row__actions">
                  {online ? (
                    <IconButton
                      size="sm"
                      label={t("accounts:actions.refresh", { name: account.username })}
                      icon={<RefreshCw size={ICON.sm} />}
                      disabled={Boolean(busy) && !rowBusy}
                      onClick={() => void perform(account, "refresh")}
                    />
                  ) : null}
                  <IconButton
                    size="sm"
                    label={t("accounts:actions.remove", { name: account.username })}
                    icon={<Trash2 size={ICON.sm} />}
                    disabled={Boolean(busy) && !rowBusy}
                    onClick={() => void remove(account)}
                  />
                </div>
              </div>
            );
          })}
        </RailList>
      ) : (
        <EmptyState
          variant="inline"
          icon={<UserRound size={ICON.xl} />}
          title={t("accounts:empty.title")}
          description={t("accounts:empty.description")}
          action={<Button variant="primary" icon={<Plus size={ICON.md} />} onClick={onAdd}>{t("accounts:addAccount")}</Button>}
        />
      )}

      <Collapse open={Boolean(error)}>
        {error ? <Notice tone="danger" className="vx-account-list__feedback">{error}</Notice> : null}
      </Collapse>
      <Collapse open={Boolean(notice)}>
        {notice ? <p className="vx-account-list__feedback" role="status">{notice}</p> : null}
      </Collapse>
    </Rail>
  );
}
