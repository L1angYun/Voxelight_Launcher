import { useTranslation } from "react-i18next";
import { PlayerAvatar } from "../../components/PlayerAvatar";
import { Button } from "../../components/ui/Button";
import { StatusMark } from "../../components/ui/StatusMark";
import { ICON } from "../../design/icons";

export function AccountChip({ name, skinUrl, renewalNeeded, selected, onOpen }: {
  name?: string;
  skinUrl?: string | null;
  renewalNeeded?: boolean;
  selected: boolean;
  onOpen: () => void;
}) {
  const { t } = useTranslation();
  const account = name ? t("shell:topbar.account", { name }) : t("common:navigation.accounts");
  const label = renewalNeeded ? `${account}. ${t("shell:topbar.signInAgain")}` : account;
  return (
    <Button className="vx-bar-control vx-topbar__account" variant="ghost" data-layer="accounts" data-tour-anchor="accounts"
      aria-label={label} aria-current={selected ? "page" : undefined} aria-keyshortcuts="Control+7" title={label} onClick={onOpen}>
      <span aria-hidden="true"><PlayerAvatar size={ICON.lg} skinUrl={skinUrl} username={name} /></span>
      {renewalNeeded ? <StatusMark className="vx-topbar__marker" state="warn" size="sm" /> : null}
    </Button>
  );
}
