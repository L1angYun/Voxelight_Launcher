import type { TFunction } from "i18next";
import type { CommandPaletteItem } from "../components/ui/CommandPalette";
import type { Instance } from "../lib/launcher";
import { navigationRegistry } from "./registry";
import type { NavigationPage } from "./navigation";
import { shortcutPages } from "./useShortcuts";

export function paletteItems({ t, implemented, instances, onNavigate, onSelectInstance, onOpenAssistant, onScenic, onHelp }: {
  t: TFunction;
  implemented: ReadonlySet<NavigationPage>;
  instances: readonly Instance[];
  onNavigate: (page: NavigationPage) => void;
  onSelectInstance: (id: string) => void;
  onOpenAssistant?: () => void;
  onScenic?: () => void;
  onHelp: () => void;
}): CommandPaletteItem[] {
  const ctrl = t("shell:shortcuts.keys.ctrl");
  const pageItems = shortcutPages(implemented)
    // Settings has its own command group below; keeping it out of Navigation
    // avoids two routes to the same destination in one list.
    .filter((item) => item.id !== "settings")
    .map((item) => ({
      id: `nav:${item.id}`,
      label: t("shell:shortcuts.actions.goTo", { page: t(item.labelKey) }),
      group: t("shell:palette.groups.navigation"),
      keywords: item.id,
      shortcut: [ctrl, String(navigationRegistry.ids().indexOf(item.id) + 1)],
      onRun: () => onNavigate(item.id),
    }));
  const settingsItems = implemented.has("settings") ? [{
    id: "nav:settings",
    label: t("shell:shortcuts.actions.goTo", { page: t("navigation.settings") }),
    group: t("shell:palette.groups.settings"),
    keywords: "settings preferences appearance game java downloads lumen about",
    shortcut: [ctrl, String(navigationRegistry.ids().indexOf("settings") + 1)],
    onRun: () => onNavigate("settings"),
  }] : [];
  const instanceItems = instances.map((instance) => ({
    id: `instance:${instance.id}`,
    label: instance.name,
    group: t("shell:palette.groups.instances"),
    keywords: `${instance.versionId} ${instance.loader ?? ""}`,
    onRun: () => onSelectInstance(instance.id),
  }));
  const actions = t("shell:palette.groups.actions");
  return [
    ...pageItems,
    ...instanceItems,
    ...settingsItems,
    ...(onOpenAssistant ? [{
      id: "action:lumen",
      label: t("shell:shortcuts.actions.assistant"),
      group: actions,
      keywords: "lumen ai",
      shortcut: [ctrl, t("shell:shortcuts.keys.shift"), "K"],
      onRun: onOpenAssistant,
    }] : []),
    ...(onScenic ? [{
      id: "action:scenic",
      label: t("shell:scenic.enter"),
      group: actions,
      keywords: "scenic world view orbit",
      onRun: onScenic,
    }] : []),
    {
      id: "action:help",
      label: t("shell:shortcuts.actions.help"),
      group: actions,
      keywords: "shortcuts help f1",
      shortcut: ["?"],
      onRun: onHelp,
    },
  ];
}
