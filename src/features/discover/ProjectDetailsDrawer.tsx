import { useTranslation } from "react-i18next";
import { useEffect, useRef, useState } from "react";
import { ArrowDownToLine, Check, Download, List } from "lucide-react";
import { ExternalLink } from "../../components/ui/ExternalLink";
import type { ResourceProject } from "../../lib/launcher";
import type { ResourceProjectDetails, ResourceSource, ResourceVersion, TargetRow } from "./types";
import { instancesFitting, type FittableInstance } from "./versionFits";
import { Button } from "../../components/ui/Button";
import { Collapse } from "../../components/ui/Collapse";
import { Dialog } from "../../components/ui/Dialog";
import { EmptyState } from "../../components/ui/Feedback";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { Notice } from "../../components/ui/Notice";
import { LatticePlaceholder } from "../../visual/lattice/LatticePlaceholder";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { ICON } from "../../design/icons";
import { formatDate, formatNumber } from "../../i18n/format";
import { errorText, loaderDisplayName } from "../../lib/formatters";
import { ProjectArt } from "./ProjectCard";
import "./discover.css";
import "./projectDetailsSupport.css";

export function ProjectDetailsDrawer({
  project,
  details,
  loading,
  error,
  onInstall,
  onInstallVersion,
  onLoadMoreVersions,
  onShowSupport,
  onRetry,
  onClose,
  source,
  targetName,
  targetKind,
  targetFixed = false,
  instances = [],
  versionsHasMore = false,
  versionsLoading = false,
  versionsError = "",
  added = false,
  waiting = false,
}: {
  project?: ResourceProject;
  details?: ResourceProjectDetails;
  loading: boolean;
  error: string;
  onInstall: () => void;
  onInstallVersion: (versionId: string) => void;
  onLoadMoreVersions: () => void;
  onShowSupport?: () => void;
  onRetry: () => void;
  onClose: () => void;
  source: ResourceSource;
  targetName: string;
  targetKind?: TargetRow["kind"];
  /** The instance whose content is being browsed is the only target. */
  targetFixed?: boolean;
  instances?: readonly FittableInstance[];
  versionsHasMore?: boolean;
  versionsLoading?: boolean;
  versionsError?: string;
  /** The bound instance already has this project. */
  added?: boolean;
  /** A project is being installed, and only one runs at a time. */
  waiting?: boolean;
}) {
  const { t, i18n } = useTranslation();
  const [fittingProject, setFittingProject] = useState<string>();
  const [descriptionOpen, setDescriptionOpen] = useState(false);
  const [descriptionOverflow, setDescriptionOverflow] = useState(false);
  const descriptionRef = useRef<HTMLParagraphElement>(null);
  const snapshot = useRef<{ project: ResourceProject; details?: ResourceProjectDetails; loading: boolean; error: string; source: ResourceSource; targetName: string; targetKind?: TargetRow["kind"]; versionsHasMore: boolean; versionsLoading: boolean; versionsError: string } | undefined>(undefined);
  const current = project ? { project, details, loading, error, source, targetName, targetKind, versionsHasMore, versionsLoading, versionsError } : undefined;
  if (current) snapshot.current = current;
  // The parent can close the drawer by dropping `project`, without going
  // through Dialog.onOpenChange. Reset the filter for every open/close so it
  // defaults to off when a project is opened again.
  const openProjectKey = project ? `${source}:${project.project_id}` : undefined;
  useEffect(() => { setFittingProject(undefined); setDescriptionOpen(false); setDescriptionOverflow(false); }, [openProjectKey]);
  const described = (current ?? snapshot.current)?.project.description;
  // The dialog opens in its own passive effect (child before parent), so this
  // passive effect can measure the clamped copy with a real client height.
  useEffect(() => {
    const node = descriptionRef.current;
    if (!node || !described || !node.clientHeight) { setDescriptionOverflow(false); return; }
    setDescriptionOverflow(node.scrollHeight > node.clientHeight + 1);
  }, [described, openProjectKey]);
  const view = current ?? snapshot.current;
  if (!view) return null;
  const shown = view.project;
  const showSupport = shown.project_type === "mod" ? onShowSupport : undefined;
  const supportName = showSupport ? t("discover:support.open", { name: shown.title }) : undefined;
  const projectKey = `${view.source}:${shown.project_id}`;
  const hasPinnedInstall = shown.project_type !== "modpack";
  const onlyFitting = hasPinnedInstall && fittingProject === projectKey;
  const noneFits = hasPinnedInstall && view.targetKind === "instance" && view.details
    && !view.versionsHasMore && !view.details.versions.some(version => version.compatible);
  const chooseAnother = noneFits && !targetFixed;
  const installLabel = chooseAnother ? t("discover:chooseAnotherInstance") : t("discover:installLatest");
  const installName = chooseAnother ? installLabel : hasPinnedInstall
    ? t("discover:installLatestInto", { name: view.targetName })
    : `${installLabel} (${t("discover:newInstanceNamed", { name: shown.title })})`;
  // A modpack only opens its own dialog, so it never waits.
  const held = waiting && hasPinnedInstall;
  const heldTitle = held ? t("discover:installWaiting") : undefined;
  const listSeparator = /^(?:zh|ja)/i.test(i18n.language) ? "、" : ", ";
  const versions = view.details?.versions ?? [];
  const fitted = (version: ResourceVersion) => instancesFitting(version, instances, shown.project_type);
  const visibleVersions = onlyFitting ? versions.filter(version => fitted(version).length > 0) : versions;
  const gameVersionSummary = (version: ResourceVersion) => {
    const shownGames = version.gameVersions.slice(0, 3).join(listSeparator);
    const remaining = version.gameVersions.length - 3;
    return remaining > 0 ? `${shownGames} +${remaining}` : shownGames;
  };
  const external = shown.external_url || (view.source === "curseforge"
    ? `https://www.curseforge.com/projects/${shown.project_id}`
    : `https://modrinth.com/${shown.project_type}/${shown.slug}`);
  const description = shown.description || t("discover:noDescription");
  const installedAction = <Button variant="ghost" icon={<Check size={ICON.md} />} disabled aria-label={t("discover:added")}>{t("discover:added")}</Button>;
  return (
    <Dialog
      open={Boolean(project)}
      onOpenChange={(open) => { if (!open) { setFittingProject(undefined); onClose(); } }}
      title={shown.title}
      headerActions={showSupport ? (
        <Button variant="secondary" size="sm" icon={<List size={ICON.sm} />} data-mod-support="details"
          aria-haspopup="dialog" aria-label={supportName} title={supportName} onClick={() => showSupport()}>
          {t("discover:support.label")}
        </Button>
      ) : null}
      closeLabel={t("common:actions.close")}
      className="vx-project-details"
      footer={<><ExternalLink url={external} variant="ghost">{t("discover:external")}</ExternalLink>{added ? installedAction : noneFits && targetFixed ? <Button variant="secondary" disabled title={errorText("resource.noCompatibleVersion", t)}>{t("discover:noCompatibleVersion")}</Button> : <Button variant="primary" icon={<Download size={ICON.md} />} disabled={view.loading || held} title={heldTitle} aria-label={installName} onClick={onInstall}>{installLabel}</Button>}</>}
    >
      <div className="vx-project-details__hero">
        <ProjectArt iconUrl={shown.icon_url} className="vx-project-details__art" />
        <div className="vx-project-details__identity">
          <p className="vx-project-details__author">{shown.author || t("discover:authorUnknown")}</p>
          <p className="vx-project-details__downloads" title={t("downloads:title")}><ArrowDownToLine size={ICON.xs} aria-hidden="true" />{formatNumber(shown.downloads, i18n.language, { notation: "compact" })}</p>
        </div>
      </div>
      <div className="vx-project-details__description-block">
        <p ref={descriptionRef} className="vx-project-details__description" data-open={descriptionOpen ? "true" : undefined}>{description}</p>
        {descriptionOverflow || descriptionOpen ? (
          <Button variant="ghost" size="sm" className="vx-project-details__description-toggle" aria-expanded={descriptionOpen} onClick={() => setDescriptionOpen(open => !open)}>
            {descriptionOpen ? t("discover:showLess") : t("discover:showMore")}
          </Button>
        ) : null}
      </div>
      <LoadingStatus active={view.loading} visuallyHidden>{t("common:status.loading")}</LoadingStatus>
      <Collapse open={Boolean(view.error)}>
        {view.error ? <Notice tone="danger" live="alert" className="vx-project-details__error"
          actions={<Button variant="secondary" size="sm" onClick={onRetry}>{t("common:actions.retry")}</Button>}>{view.error}</Notice> : null}
      </Collapse>
      {/* Without an answer nothing is known about the versions, least of all that none fits. */}
      {view.error && !view.details ? null : <section className="vx-project-details__section">
        <h3>{t("discover:versions")}</h3>
        {hasPinnedInstall && view.source === "modrinth" && versions.length > 0 ? <p className="vx-project-details__notice">{t("discover:installVersionNotice")}</p> : null}
        {hasPinnedInstall && versions.length ? <label className="vx-project-details__version-filter">
          <input type="checkbox" checked={onlyFitting} onChange={event => setFittingProject(event.target.checked ? projectKey : undefined)} />
          <span>{t("discover:fits.onlyMine")}</span>
        </label> : null}
        <SectionPanel selectionKey={view.loading ? "loading" : projectKey} className="vx-project-details__versions-body">
          {view.loading ? <LatticePlaceholder active rows={3} variant="row" /> : versions.length ? (visibleVersions.length ? <div className="vx-resource-list">{visibleVersions.map((version) => {
            const rowTitle = version.name || version.versionNumber || version.id;
            return (
              <div className="vx-resource-row vx-project-details__version-row" key={version.id}>
                <div className="vx-project-details__version-copy">
                  <strong title={rowTitle}>{rowTitle}</strong>
                  {version.gameVersions.length || version.loaders.length ? <small className="vx-project-details__version-meta">
                    {version.gameVersions.length ? <span className="vx-project-details__game-versions" title={version.gameVersions.join(listSeparator)}>{gameVersionSummary(version)}</span> : null}
                    {version.loaders.length ? <span className="vx-project-details__loaders" title={version.loaders.join(listSeparator)}>{version.loaders.map(loader => loaderDisplayName(loader, t)).join(listSeparator)}</span> : null}
                  </small> : null}
                </div>
                <small className="vx-project-details__date">{formatDate(version.datePublished, i18n.language)}</small>
                {hasPinnedInstall ? added
                  ? <Button variant="ghost" size="sm" icon={<Check size={ICON.sm} />} disabled aria-label={t("discover:added")}>{t("discover:added")}</Button>
                  : <Button variant="secondary" size="sm"
                    disabled={view.targetKind !== undefined && !version.compatible || held} title={heldTitle}
                    aria-label={t("discover:installVersion", { version: rowTitle })}
                    onClick={() => onInstallVersion(version.id)}>{t("discover:install")}</Button>
                  : null}
              </div>
            );
          })}</div> : <p className="vx-project-details__version-empty" role="status">{t("discover:fits.empty")}</p>) : <EmptyState graphic="voxel" title={t("discover:noVersions")} />}
        </SectionPanel>
        {view.versionsHasMore ? (
          <div className="vx-project-details__more">
            <Button variant="secondary" size="sm" onClick={onLoadMoreVersions} disabled={view.versionsLoading}>
              {view.versionsLoading ? t("common:status.loading") : t("discover:loadMoreVersions")}
            </Button>
            {view.versionsError ? <Notice tone="danger" live="alert">{errorText(view.versionsError, t)}</Notice> : null}
          </div>
        ) : null}
      </section>}
      {view.details ? (
        <section className="vx-project-details__section">
          <h3>{t("discover:dependencies")}</h3>
          {view.details.dependencies.length ? <div className="vx-resource-list">{view.details.dependencies.map((dependency) => (
            <div className="vx-resource-row" key={`${dependency.projectId}-${dependency.kind}`}>
              <div><strong>{dependency.name || t("discover:dependency.unnamed")}</strong></div>
              <span className="vx-dependency-kind" data-kind={dependency.kind}>{t(`discover:dependency.${dependency.kind}`)}</span>
            </div>
          ))}</div> : <EmptyState variant="inline" title={t("discover:noDependencies")} />}
        </section>
      ) : null}
    </Dialog>
  );
}
