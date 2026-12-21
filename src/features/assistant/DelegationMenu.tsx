// SPDX-License-Identifier: GPL-3.0-only
import { useTranslation } from "react-i18next";
import { Boxes, Check, Cpu, GitFork, ScanSearch, WandSparkles } from "lucide-react";
import { MenuButton, MenuItem } from "../../components/ui/Menu";
import { ICON } from "../../design/icons";

// This is a draft shortcut. Only an actual delegate_task trace can show
// that a specialist ran. Preserve anything the player has edited.
export function DelegationMenu({ draft, disabled, onChange }: {
  draft: string; disabled: boolean; onChange: (draft: string) => void;
}) {
  const { t } = useTranslation();
  const options = [
    { label: t("shell:assistant.threads.auto"), prompt: t("shell:assistant.threads.autoPrompt"), icon: WandSparkles },
    { label: t("shell:assistant.threads.environment"), prompt: t("shell:assistant.threads.environmentPrompt"), icon: Cpu },
    { label: t("shell:assistant.threads.inventory"), prompt: t("shell:assistant.threads.inventoryPrompt"), icon: Boxes },
    { label: t("shell:assistant.threads.troubleshooting"), prompt: t("shell:assistant.threads.troubleshootingPrompt"), icon: ScanSearch },
  ];
  const selected = options.find(({ prompt }) => draft === prompt || draft.endsWith("\n\n" + prompt));
  function choose(prompt: string) {
    if (disabled) return;
    const base = selected ? draft.slice(0, Math.max(0, draft.length - selected.prompt.length - 2)) : draft;
    onChange(selected?.prompt === prompt ? base : base.trim() ? base + "\n\n" + prompt : prompt);
  }
  return (
    <MenuButton label={t("shell:assistant.threads.delegate")} title={t("shell:assistant.threads.delegateHint")}
      className={selected ? "vx-threads__delegate--added" : undefined}
      disabled={disabled} labelIcon={selected ? <Check /> : <GitFork />}>
      {options.map(option => {
        const Icon = selected === option ? Check : option.icon;
        return (
          <MenuItem key={option.label} onSelect={() => choose(option.prompt)} disabled={disabled}>
            <Icon size={ICON.sm} aria-hidden="true" />
            {option.label}
          </MenuItem>
        );
      })}
    </MenuButton>
  );
}
