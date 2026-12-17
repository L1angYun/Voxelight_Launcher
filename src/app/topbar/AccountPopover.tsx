import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useLauncher } from "../controller/LauncherProvider";
import { LauncherPopover, useLauncherPopover, type PopupPlacement } from "../../components/InstanceSwitcher";
import { PlayerAvatar } from "../../components/PlayerAvatar";
import { Badge } from "../../components/ui/Badge";
import { Button } from "../../components/ui/Button";
import { Collapse } from "../../components/ui/Collapse";
import { ListRow } from "../../components/ui/ListRow";
import { Notice } from "../../components/ui/Notice";
import { StatusMark } from "../../components/ui/StatusMark";
import { LoginDialog } from "../../features/accounts/LoginDialog";
import { accountErrorText } from "../../features/accounts/utils";
import { command } from "../../lib/launcher";

/** Props shared by the bar chip and Home's dock account row (L-03). */
export interface AccountPopoverProps {
  anchorRef: RefObject<HTMLButtonElement | null>;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** `below` from the bar chip; `above` from Home's dock row. */
  placement?: PopupPlacement;
  /** `start` keeps the panel over a wide dock row; the bar chip uses `end`. */
  align?: "start" | "end";
  id?: string;
  onManage: () => void;
  renewalNeeded?: boolean;
}

/** Controlled layer for any account button, including the Home dock row. */
export function AccountPopover({
  anchorRef, open, onOpenChange, placement = "below", align = "end", id, onManage, renewalNeeded,
}: AccountPopoverProps) {
  const { t } = useTranslation();
  const { activeAccount, accountAppearance, data, config, reload } = useLauncher();
  const layer = useLauncherPopover({ anchorRef, placement, align, size: [320, 440], onClose: () => onOpenChange(false) });
  const { show, open: present, dismiss } = layer;
  useLayoutEffect(() => {
    if (open) show();
    else if (present) dismiss();
  }, [dismiss, open, present, show]);
  // Popovers start on their first control, after DL-06 has focused the panel.
  useLayoutEffect(() => {
    if (!present) return;
    const root = layer.contentRef.current;
    const first = root?.querySelector<HTMLElement>("button:not(:disabled):not([aria-disabled='true'])");
    (first ?? root)?.focus({ preventScroll: true });
  }, [layer.contentRef, present]);
  const switching = useRef(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [loginOpen, setLoginOpen] = useState(false);
  const [loginUsed, setLoginUsed] = useState(false);
  const accounts = (data.accounts ?? []).filter(account => account.id !== activeAccount?.id);
  const expired = renewalNeeded ?? (activeAccount?.expiresAt != null && activeAccount.expiresAt * 1000 <= Date.now());
  const label = t("accounts:listTitle");
  const type = (accountType: string) => t(`accounts:type.${accountType}`, { defaultValue: t("accounts:type.unknown") });

  function openLogin() {
    layer.dismiss();
    setLoginUsed(true);
    setLoginOpen(true);
  }

  async function select(accountId: string) {
    if (switching.current) return;
    switching.current = true;
    setBusy(true);
    setError("");
    // Keep focus in the layer while native selection and reload are pending.
    layer.contentRef.current?.focus({ preventScroll: true });
    try {
      await command("select_account", { accountId });
      await reload();
      if (layer.popup.openRef.current) layer.dismiss();
    } catch (cause) {
      setError(accountErrorText(cause, t));
    } finally {
      switching.current = false;
      setBusy(false);
    }
  }

  return <>
    <LauncherPopover layer={layer} id={id} className="vx-account-popup" label={label}>
      <div className="vx-launcher-popover__body vx-account-popup__body">
        {activeAccount ? <ListRow divider={false} size="lg" className="vx-account-popup__current"
          leading={<PlayerAvatar username={activeAccount.username} skinUrl={accountAppearance?.skinUrl} size={32} />}
          title={activeAccount.username}
          description={<Badge>{type(activeAccount.type)}</Badge>}
          actions={expired ? <Button size="sm" variant="ghost" className="vx-account-popup__renew" onClick={openLogin} disabled={busy}
            icon={<StatusMark state="warn" size="sm" />}>{t("shell:topbar.signInAgain")}</Button> : undefined} />
          : <p className="vx-account-popup__empty">{t("accounts:empty.title")}</p>}
        <Collapse open={Boolean(error)}>{error ? <Notice tone="danger" className="vx-launcher-popover__error">{error}</Notice> : null}</Collapse>
        {accounts.length ? <ul className="vx-account-popup__choices" aria-label={t("shell:accountPopover.otherAccounts")}>
          {accounts.map(account => <ListRow as="li" key={account.id} divider={false} title={account.username}
            leading={<PlayerAvatar username={account.username} skinUrl={account.skinUrl} size={24} />}
            description={type(account.type)} disabled={busy} onClick={() => void select(account.id)} />)}
        </ul> : null}
      </div>
      <footer className="vx-launcher-popover__footer vx-account-popup__footer">
        <Button variant="ghost" size="sm" disabled={busy} onClick={openLogin}>{t("accounts:addAccount")}</Button>
        <Button variant="secondary" size="sm" onClick={() => { layer.dismiss(); onManage(); }}>{t("shell:accountPopover.manage")}</Button>
      </footer>
    </LauncherPopover>
    {loginUsed ? <LoginDialog open={loginOpen} onOpenChange={setLoginOpen} config={config}
      builtinClientId={data.capabilities.microsoftBuiltinClientId === true} onChanged={reload}
      hasMicrosoftAccount={data.accounts.some((account) => account.type === "microsoft")} /> : null}
  </>;
}
