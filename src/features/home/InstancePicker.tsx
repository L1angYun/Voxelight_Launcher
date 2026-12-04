import { useTranslation } from "react-i18next";
import type { Instance } from "../../lib/launcher";
import { AnchoredListbox, type ListboxOption } from "../../components/ui/AnchoredListbox";
import { glyphLoader, glyphVersion, InstanceGlyph } from "../../components/InstanceGlyphs";
import { instanceSummary, instanceVersionLine } from "./instanceSummary";
import { useInstanceGameVersion } from "./useInstanceGameVersion";

export function InstancePicker({ instance, instances, onSelectInstance, onOpenChange }: {
  instance?: Instance; instances: Instance[]; onSelectInstance: (id?: string) => void;
  onOpenChange?: (open: boolean) => void;
}) {
  const { t, i18n } = useTranslation();
  const gameVersion = useInstanceGameVersion(instance);
  const listSeparator = /^(?:zh|ja)/i.test(i18n.language) ? "、" : ", ";
  const options: ListboxOption[] = instances.map((item) => {
    const summary = instanceSummary(item, t);
    return {
      value: item.id,
      label: item.name,
      icon: <InstanceGlyph loader={glyphLoader(item.loader)} version={glyphVersion(item.versionId)} />,
      metadata: summary.join(listSeparator),
      dataAttributes: { "data-instance-id": item.id },
    };
  });
  const activeGlyph = instance
    ? <InstanceGlyph loader={glyphLoader(instance.loader)} version={glyphVersion(instance.versionId)} />
    : undefined;
  return (
    <AnchoredListbox
      id="home-instance"
      material="glass"
      embedded
      value={instance?.id ?? ""}
      options={options}
      // The closed picker says what will launch; "Switch instance" is its tooltip.
      triggerLabel={instance ? instanceVersionLine(instance, t, gameVersion) : t("home:switchInstance")}
      triggerTitle={t("home:switchInstance")}
      triggerIcon={activeGlyph}
      showSelectedMetadata={false}
      aria-label={t("home:instance")}
      onChange={(value) => onSelectInstance(value || undefined)}
      onOpenChange={onOpenChange}
      minimumMenuWidth={320}
      triggerClassName="vx-instance-picker__trigger"
      popupClassName="vx-instance-picker__popover"
    />
  );
}
