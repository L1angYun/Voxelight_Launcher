import { useId } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "../components/ui/Button";
import { Dialog } from "../components/ui/Dialog";
import { Kbd } from "../components/ui/Kbd";
import type { NavigationPage } from "./FloatingNav";
import { navigationRegistry } from "./registry";
import { shortcutPages } from "./useShortcuts";
import "./tour.css";
import "../components/ui/command-palette.css";

/** One action, reachable by one or more key combinations. */
interface ShortcutEntry {
  combos: string[][];
  label: string;
}

interface ShortcutGroup {
  id: "navigation" | "layers" | "general";
  entries: ShortcutEntry[];
}

export function ShortcutHelp({
  open,
  onOpenChange,
  onShowTour,
  implemented,
  canShowTour = true,
  showAssistant = false,
  showPalette = false,
  showTaskLayer = true,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onShowTour: () => void;
  implemented: ReadonlySet<NavigationPage>;
  canShowTour?: boolean;
  showAssistant?: boolean;
  showPalette?: boolean;
  showTaskLayer?: boolean;
}) {
  const { t } = useTranslation();
  const headingId = useId();
  const ctrl = t("shell:shortcuts.keys.ctrl");
  const shift = t("shell:shortcuts.keys.shift");
  const pages = shortcutPages(implemented);
  const goTo = (page: string) => t("shell:shortcuts.actions.goTo", { page });
  const pageEntry = (item: (typeof pages)[number]): ShortcutEntry => {
    // The number is the registry position, not the position in a compacted
    // list: useShortcuts resolves Ctrl+digit against navigationRegistry too.
    const number = navigationRegistry.ids().indexOf(item.id) + 1;
    // A page with two shortcuts (Settings: Ctrl+5 and Ctrl+,) is one action, so
    // it is listed once with both key combinations.
    return {
      combos: [[ctrl, String(number)], ...(item.id === "settings" ? [[ctrl, ","]] : [])],
      label: goTo(t(item.labelKey)),
    };
  };
  const navigation = pages.filter((item) => item.placement !== "layer").map(pageEntry);
  const layers = pages.filter((item) => item.placement === "layer").map(pageEntry);
  const general: ShortcutEntry[] = [
    ...(showPalette ? [{ combos: [[ctrl, "K"]], label: t("shell:shortcuts.actions.palette") }] : []),
    ...(showAssistant ? [{ combos: [[ctrl, shift, "K"]], label: t("shell:shortcuts.actions.assistant") }] : []),
    ...(showTaskLayer ? [{ combos: [[ctrl, "J"]], label: t("shell:shortcuts.actions.taskLayer") }] : []),
    { combos: [[ctrl, "F"]], label: t("shell:shortcuts.actions.search") },
    { combos: [["?"], [t("shell:shortcuts.keys.f1")]], label: t("shell:shortcuts.actions.help") },
  ];
  const groups: ShortcutGroup[] = [
    { id: "navigation", entries: navigation },
    { id: "layers", entries: layers },
    { id: "general", entries: general },
  ];
  const groupLabels: Record<ShortcutGroup["id"], string> = {
    navigation: t("shell:shortcuts.groups.navigation"),
    layers: t("shell:shortcuts.groups.layers"),
    general: t("shell:shortcuts.groups.general"),
  };

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={t("shell:shortcuts.title")}
      description={t("shell:shortcuts.description")}
      closeLabel={t("common:a11y.closeDialog")}
      className="vx-shortcuts-dialog"
      footer={
        <Button variant="secondary" disabled={!canShowTour} onClick={() => {
          onOpenChange(false);
          onShowTour();
        }}>
          {t("shell:tour.showAgain")}
        </Button>
      }
    >
      <div className="vx-shortcut-help">
        {groups.filter((group) => group.entries.length > 0).map((group) => (
          <section className="vx-shortcut-help__group" key={group.id} data-shortcut-group={group.id}
            aria-labelledby={`${headingId}-${group.id}`}>
            <h3 className="vx-shortcut-help__heading" id={`${headingId}-${group.id}`}>
              {groupLabels[group.id]}
            </h3>
            <dl className="vx-shortcut-help__list">
              {group.entries.map((entry) => (
                <div className="vx-shortcut-help__row" key={entry.label}>
                  <dt>{entry.label}</dt>
                  <dd>
                    {entry.combos.map((combo, comboIndex) => (
                      <span className="vx-shortcut-help__combo" key={combo.join("+")}>
                        {comboIndex > 0 ? <span className="vx-shortcut-help__or">{t("shell:shortcuts.or")}</span> : null}
                        {combo.map((key, keyIndex) => (
                          <span className="vx-shortcut-help__key" key={`${key}-${keyIndex}`}>
                            {keyIndex > 0 ? <span className="vx-shortcut-help__plus" aria-hidden="true">+</span> : null}
                            <Kbd className="vx-shortcut-help__keycap">{key}</Kbd>
                          </span>
                        ))}
                      </span>
                    ))}
                  </dd>
                </div>
              ))}
            </dl>
          </section>
        ))}
      </div>
    </Dialog>
  );
}
