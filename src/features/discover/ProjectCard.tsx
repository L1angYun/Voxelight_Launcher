import { useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowDownToLine, Check, Download, Info, ListChecks, ListPlus, Package, Plus, Star } from "lucide-react";
import type { ResourceProject } from "../../lib/launcher";
import { Button, IconButton } from "../../components/ui/Button";
import { CardGlow } from "../../components/ui/CardGlow";
import { StatusMark } from "../../components/ui/StatusMark";
import { LatticeFrame } from "../../visual/lattice/LatticeFrame";
import { LatticeProgress } from "../../visual/lattice/LatticeProgress";
import { ICON } from "../../design/icons";
import { formatNumber } from "../../i18n/format";
import { cn } from "../../lib/utils";
import { focusIsLost } from "../../lib/useHeldFocus";
import { loaderDisplayName } from "../../lib/formatters";
import { instancesFittingProject, projectDeclaredLoaders, projectTargetFit, type FittableInstance } from "./versionFits";
import { supportPreview } from "./modSupport";
import "./projectSupportLink.css";

/** The project's icon over a Package tile. The tile shows while the icon loads and again if it fails; it hides once the icon has loaded so transparent icons do not show it through. */
export function ProjectArt({ iconUrl, className }: { iconUrl: string | null; className: string }) {
  const [loaded, setLoaded] = useState<string | null>(null);
  return (
    <div className={className} aria-hidden="true" data-loaded={iconUrl && loaded === iconUrl ? "true" : undefined}>
      <Package size={ICON.xl} />
      {iconUrl ? <img key={iconUrl} src={iconUrl} alt="" loading="lazy" onLoad={() => setLoaded(iconUrl)} onError={(event) => { event.currentTarget.hidden = true; }} /> : null}
    </div>
  );
}

export function ProjectCard({ project, targetName, filterSummary, gameVersion, targetLoader, instances = [], selected = false, bound = false, added = false, installing = false, landed = false, waiting = false, queued, onQueue, favorite, onFavorite, onOpen, onShowSupport, onInstall }: {
  project: ResourceProject;
  targetName: string;
  /** A search match alone does not establish compatibility with an install target. */
  filterSummary?: string;
  /** Only set when the list was filtered to the target. */
  gameVersion?: string;
  /** The install target's loader: null or "vanilla" for a target that cannot load mods, undefined when unknown. */
  targetLoader?: string | null;
  /** Resolved local instances to list in the compatibility tooltip. */
  instances?: readonly FittableInstance[];
  selected?: boolean;
  /** Browsing an instance's Content tab: the row action adds to that instance. */
  bound?: boolean;
  /** The bound instance already has this project. */
  added?: boolean;
  /** This project's install request is in flight. */
  installing?: boolean;
  /** This project's install has just finished. */
  landed?: boolean;
  /** Another project's is, and only one runs at a time. */
  waiting?: boolean;
  queued?: boolean;
  onQueue?: (origin: HTMLElement) => void;
  favorite?: boolean;
  onFavorite?: () => void;
  onOpen: () => void;
  onShowSupport?: () => void;
  onInstall: () => void;
}) {
  const { t, i18n } = useTranslation();
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const titleId = useId();
  const isModpack = project.project_type === "modpack";
  // A modpack only opens its own dialog, so it never waits.
  const held = waiting && !isModpack && !added;
  const installRef = useRef<HTMLButtonElement>(null);
  const detailsRef = useRef<HTMLButtonElement>(null);
  const installHadFocus = useRef(false);
  // "Added" is not a button any more, so the focus moves on to Details.
  useLayoutEffect(() => {
    if (installing) {
      installHadFocus.current = document.activeElement === installRef.current;
      return;
    }
    if (!installHadFocus.current) return;
    installHadFocus.current = false;
    if (added && (focusIsLost() || document.activeElement === installRef.current)) detailsRef.current?.focus({ preventScroll: true });
  }, [added, installing]);
  const declaredLoaders = projectDeclaredLoaders(project);
  const listSeparator = /^(?:zh|ja)/i.test(i18n.language) ? "、" : ", ";
  const showSupport = project.project_type === "mod" && Boolean(onShowSupport);
  const preview = useMemo(() => {
    if (!showSupport) return "";
    const versions = supportPreview(project.versions);
    return versions.slice(0, 2).join(listSeparator) + (versions.length > 2 ? "…" : "");
  }, [showSupport, project.versions, listSeparator]);
  const supportTitle = showSupport ? t("discover:support.open", { name: project.title }) : undefined;
  const previewId = preview ? `${titleId}-preview` : undefined;
  const loaderNames = declaredLoaders.map(loader => loaderDisplayName(loader, t)).join(listSeparator);
  const fit = isModpack ? { state: "unknown" as const } : projectTargetFit(project, gameVersion, targetLoader);
  const compatibility = (() => {
    if (isModpack) return;
    if (fit.state === "fits") {
      const text = filterSummary
        ? t("discover:fits.filtered", { name: targetName, filters: filterSummary })
        : t("discover:fits.label", { name: targetName });
      return { state: "ok" as const, text };
    }
    if (fit.state === "needsLoader") {
      const reason = fit.loader ? t("discover:needs", { loader: loaderDisplayName(fit.loader, t) }) : t("discover:needsLoader");
      return { state: "warning" as const, text: filterSummary ? `${filterSummary} — ${reason}` : reason };
    }
    if (fit.state === "needsVersion") {
      return { state: "unknown" as const, text: t("discover:noVersionFor", { version: filterSummary || fit.version }) };
    }
    if (filterSummary) return { state: "unknown" as const, text: t("discover:filter.applied", { filters: filterSummary }) };
  })();
  const fittingInstances = fit.state === "fits" && instances.length > 0 ? instancesFittingProject(project, instances) : [];
  const fittingTitle = (() => {
    if (!fittingInstances.length) return undefined;
    const names = fittingInstances.slice(0, 5).map((item) => item.name);
    const remaining = fittingInstances.length - names.length;
    return remaining > 0
      ? `${names.join(", ")}${t("discover:fits.more", { count: remaining })}`
      : names.join(", ");
  })();
  const action = bound
    ? added
      ? { variant: "ghost" as const, icon: <Check size={ICON.sm} />, label: t("discover:added"), aria: t("discover:added"), disabled: true }
      : { variant: "ghost" as const, icon: <Plus size={ICON.sm} />, label: t("discover:add"), aria: t("discover:addNamed", { name: project.title, target: targetName }), disabled: installing }
    : isModpack
      ? { variant: "secondary" as const, icon: <Package size={ICON.sm} />, label: t("discover:newInstance"), aria: t("discover:newInstanceNamed", { name: project.title }), disabled: installing }
      : { variant: "secondary" as const, icon: <Download size={ICON.sm} />, label: t("discover:install"), aria: t("discover:installTarget.installInto", { name: targetName }), disabled: installing };
  return (
    <article className={cn("vx-project-card", selected && "is-selected")} data-project-id={project.project_id} data-queued={queued || undefined} data-visual-owner="lattice" data-card-glow-host="" tabIndex={-1} aria-labelledby={titleId} aria-busy={installing || undefined} onMouseEnter={() => setHovered(true)} onMouseLeave={() => setHovered(false)} onFocus={(event) => { if (event.target === event.currentTarget) setFocused(true); }} onBlur={(event) => { if (event.target === event.currentTarget) setFocused(false); }} onClick={(event) => {
      // The Details button's ::after stretches over the whole card. This
      // fallback keeps the card clickable without layout hit-testing too.
      if ((event.target as Element).closest("button, a, input, select, textarea, [role='button']")) return;
      onOpen();
    }}>
      <LatticeFrame hovered={hovered} focused={focused} selected={selected} signature={project.project_id} />
      <CardGlow />
      <ProjectArt iconUrl={project.icon_url} className="vx-project-card__art" />
      {landed ? <span className="vx-project-card__landed" data-arrive-skip="" aria-hidden="true"><Check className="vx-check-draw" size={ICON.sm} /></span> : null}
      <div className="vx-project-card__body">
        <div className="vx-project-card__identity">
          <h3 id={titleId} title={project.title}>{project.title}</h3>
          {project.author ? <span title={project.author}>{project.author}</span> : null}
          {showSupport ? <button type="button" className="vx-project-card__support" data-mod-support="card"
            aria-haspopup="dialog" aria-label={supportTitle} aria-describedby={previewId} title={supportTitle} onClick={() => onShowSupport?.()}>
            <span>{t("discover:support.label")}</span>
            {preview ? <span id={previewId} className="vx-project-card__support-preview">{preview}</span> : null}
          </button> : null}
        </div>
        <p className="vx-project-card__description">{project.description || t("discover:noDescription")}</p>
        <div className="vx-project-card__meta">
          <span className="vx-project-card__downloads" title={t("downloads:title")}><ArrowDownToLine size={ICON.xs} aria-hidden="true" />{formatNumber(project.downloads, i18n.language, { notation: "compact" })}</span>
          {loaderNames ? <span className="vx-project-card__loaders" title={loaderNames}>{loaderNames}</span> : null}
          {compatibility ? <span className="vx-project-card__compatibility" data-compatible={fit.state === "unknown" ? undefined : fit.state === "fits"} title={fit.state === "fits" ? fittingTitle ?? compatibility.text : compatibility.text}>
            <StatusMark state={compatibility.state} />
            <span>{compatibility.text}</span>
          </span> : null}
        </div>
      </div>
      <div className="vx-project-card__action-stack">
        <div className="vx-project-card__actions">
          <Button ref={installRef} variant={action.variant} size="sm" className="vx-project-card__install" icon={action.icon} aria-label={action.aria} loading={installing}
            disabled={action.disabled || held} title={held ? t("discover:installWaiting") : undefined} onClick={onInstall}>{action.label}</Button>
          <Button ref={detailsRef} variant="ghost" size="sm" className="vx-project-card__details" icon={<Info size={ICON.sm} />} aria-current={selected || undefined} onClick={onOpen}>{t("discover:details")}</Button>
        </div>
        {onQueue || onFavorite ? <div className="vx-project-tools">
          {onFavorite ? <IconButton size="sm" icon={<Star fill={favorite ? "currentColor" : "none"} />}
            aria-pressed={Boolean(favorite)} label={t(favorite ? "discover:queue.unstar" : "discover:queue.star", { name: project.title })}
            onClick={onFavorite} /> : null}
          {onQueue && !isModpack && !added ? <IconButton size="sm" className="vx-queue-toggle"
            icon={queued ? <ListChecks /> : <ListPlus />} aria-pressed={Boolean(queued)} disabled={installing || held}
            label={t(queued ? "discover:queue.remove" : "discover:queue.add", { name: project.title })}
            onClick={event => onQueue(event.currentTarget)} /> : null}
        </div> : null}
        {installing ? <LatticeProgress variant="compact" className="vx-project-card__progress" completed={0} total={0} status="unknown" label={t("discover:installing")} /> : null}
      </div>
    </article>
  );
}
