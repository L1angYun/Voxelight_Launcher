import { useTranslation } from "react-i18next";
import { Button } from "../../components/ui/Button";
import { LumenMark } from "../../components/ui/LumenStar";
import { assistantShortcut } from "../useShortcuts";

/** Opens Lumen from any page. It is there only once Lumen is set up. */
export function LumenTrigger({ onOpen }: { onOpen: () => void }) {
  const { t } = useTranslation();
  const keys = assistantShortcut(t);
  const label = t("shell:shortcuts.actions.assistant");
  return (
    <Button className="vx-bar-control vx-topbar__lumen" variant="ghost" icon={<LumenMark />}
      aria-label={label} aria-haspopup="dialog" aria-keyshortcuts="Control+Shift+K"
      title={`${label} (${keys.join("+")})`} onClick={onOpen} />
  );
}
