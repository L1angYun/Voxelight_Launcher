// SPDX-License-Identifier: GPL-3.0-only
import { Footprints, PersonStanding, Timer } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useAppearance } from "../../app/AppearanceProvider";
import { Segmented } from "../../components/ui/Segmented";
import { GlassSurface } from "../../visual/glass/GlassSystem";
import type { CharacterAnimation } from "../../visual/character/CharacterCanvas";
import "./HomeAnimationSelector.css";

export type HomeAnimationMode = Exclude<CharacterAnimation, "none">;
export interface HomeAnimationSelectorProps {
  value: HomeAnimationMode;
  onChange(value: HomeAnimationMode): void;
  visible?: boolean;
  disabled?: boolean;
  "aria-label"?: string;
}

/**
 * The three poses side by side on one glass pill. A choice that changes the
 * preview right below it is shown whole, not in a menu: a menu would open
 * over the character it is previewing.
 */
export function HomeAnimationSelector({ value, onChange, visible = false, disabled = false, "aria-label": label }: HomeAnimationSelectorProps) {
  const { t } = useTranslation();
  const { effects, reducedMotion, reducedTransparency, highContrast } = useAppearance();
  const staticMotion = effects !== "full" || reducedMotion || reducedTransparency || highContrast;
  return <div className="vx-home-animation-selector" data-visible={visible} data-motion={staticMotion ? "reduced" : "full"}>
    <GlassSurface variant="control" className="vx-home-animation-selector__surface">
      <Segmented<HomeAnimationMode> semantic="toggle" className="vx-home-animation-selector__choices"
        label={label ?? t("home:animationMode")} value={value} onChange={onChange} options={[
          { value: "idle", label: t("home:anim.idle"), icon: <PersonStanding size={16} aria-hidden="true" />, disabled },
          { value: "walk", label: t("home:anim.walk"), icon: <Footprints size={16} aria-hidden="true" />, disabled },
          { value: "run", label: t("home:anim.run"), icon: <Timer size={16} aria-hidden="true" />, disabled },
        ]} />
    </GlassSurface>
  </div>;
}
