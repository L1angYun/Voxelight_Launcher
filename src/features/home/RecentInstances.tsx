import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { Instance } from "../../lib/launcher";
import { CardGlow, useCardGlowContainer } from "../../components/ui/CardGlow";
import { LatticeFrame } from "../../visual/lattice/LatticeFrame";
import { glyphLoader, glyphVersion, InstanceGlyph } from "../../components/InstanceGlyphs";
import { instanceSummary } from "./instanceSummary";
import { formatLastPlayed } from "./launchConsoleHelpers";
import { cn } from "../../lib/utils";

export function RecentInstances({
  instances,
  selectedId,
  runningIds,
  onSelect,
}: {
  instances: Instance[];
  selectedId?: string;
  runningIds?: ReadonlySet<string>;
  onSelect: (id: string) => void;
}) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? i18n.language;
  const listSeparator = /^(?:zh|ja)/i.test(locale) ? "、" : ", ";
  const [hovered, setHovered] = useState<string>();
  const [focused, setFocused] = useState<string>();
  const sectionRef = useRef<HTMLElement>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const focusAfterSelection = useRef<string>(undefined);
  // The hook re-checks the resolved effects tier and pointer capabilities
  // before binding, so this provider-free row stays silent in Lite/RM/HC/touch.
  useCardGlowContainer(sectionRef, true);
  useLayoutEffect(() => {
    const requested = focusAfterSelection.current;
    focusAfterSelection.current = undefined;
    if (requested && requested === selectedId && document.activeElement === document.body) {
      headingRef.current?.focus();
    }
  }, [selectedId]);
  if (instances.length < 2) return null;
  const recent = [...instances]
    .filter((instance) => instance.id !== selectedId)
    .sort((a, b) => (b.lastPlayed ?? b.createdAt).localeCompare(a.lastPlayed ?? a.createdAt) || a.id.localeCompare(b.id))
    .slice(0, 4);
  if (recent.length === 0) return null;
  return (
    <section className="vx-recent" aria-labelledby="recent-instances-title" ref={sectionRef}>
      <div className="vx-section-heading">
        <h2 id="recent-instances-title" ref={headingRef} tabIndex={-1}>{t("home:recentInstances")}</h2>
      </div>
      <div className="vx-recent__grid">
        {recent.map((instance) => {
          const running = runningIds?.has(instance.id) ?? false;
          const summary = instanceSummary(instance, t);
          const metaText = summary.length > 0
            ? summary.join(listSeparator)
            : formatLastPlayed(instance.lastPlayed, locale);
          return (
            <button
              key={instance.id}
              type="button"
              className={cn("vx-recent-card")}
              data-instance-id={instance.id}
              data-visual-owner="lattice"
              data-card-glow-host=""
              data-running={running || undefined}
              onClick={(event) => {
                if (document.activeElement === event.currentTarget) focusAfterSelection.current = instance.id;
                onSelect(instance.id);
              }}
              onMouseEnter={() => setHovered(instance.id)}
              onMouseLeave={() => setHovered(undefined)}
              onFocus={(event) => setFocused(event.currentTarget.matches(":focus-visible") ? instance.id : undefined)}
              onBlur={() => setFocused(undefined)}
            >
              <LatticeFrame signature={instance.id} hovered={hovered === instance.id} focused={focused === instance.id} selected={false} />
              <CardGlow />
              <span className="vx-recent-card__icon" aria-hidden="true">
                <InstanceGlyph loader={glyphLoader(instance.loader)} version={glyphVersion(instance.versionId)} />
              </span>
              <span className="vx-recent-card__name" title={instance.name}>{instance.name}</span>
              <span className="vx-recent-card__meta">
                {running ? <span className="vx-launch-console__status-dot" aria-hidden="true" /> : null}
                {running ? <span className="sr-only">{t("home:running")}</span> : null}
                <span className="vx-recent-card__summary">{metaText}</span>
              </span>
            </button>
          );
        })}
      </div>
    </section>
  );
}
