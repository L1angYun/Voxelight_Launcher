import { Search } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "../../components/ui/Button";
import { Kbd } from "../../components/ui/Kbd";

export function SearchTrigger({ onOpen }: { onOpen: () => void }) {
  const { t } = useTranslation();
  return (
    <Button className="vx-bar-control vx-topbar__search" variant="ghost" icon={<Search />}
      aria-label={t("shell:topbar.search")} aria-haspopup="dialog" aria-keyshortcuts="Control+K"
      title={t("shell:topbar.searchHint")} onClick={onOpen}>
      <span className="vx-topbar__search-text" aria-hidden="true">{t("common:actions.search")}</span>
      <Kbd aria-hidden="true">{t("shell:shortcuts.keys.ctrl")} K</Kbd>
    </Button>
  );
}
