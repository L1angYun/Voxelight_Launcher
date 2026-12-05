import { useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Box, Download, Layers3, Package, Search, Sparkles } from "lucide-react";
import { command, type Instance } from "../../lib/launcher";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { useOverture } from "../../visual/overture/OvertureProvider";
import { Button } from "../../components/ui/Button";
import { useCardGlowContainer } from "../../components/ui/CardGlow";
import { Select } from "../../components/ui/Select";
import { EmptyState } from "../../components/ui/Feedback";
import { ErrorBanner } from "../../components/ui/ErrorSurface";
import { ICON } from "../../design/icons";
import { useMotionTier } from "../../design/useMotionTier";
import { ProjectCard } from "./ProjectCard";
import { ProjectDetailsDrawer } from "./ProjectDetailsDrawer";
import { CreateInstanceDialog } from "../library/CreateInstanceDialog";
import { DISCOVER_RESULT_LIMIT, DISCOVER_SORTS, useDiscover, type DiscoverSort } from "./useDiscover";
import { InstallTargetDialog } from "./InstallTargetDialog";
import { PageHeader, PageShell } from "../../components/ui/PageShell";
import { Segmented } from "../../components/ui/Segmented";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { LatticePlaceholder } from "../../visual/lattice/LatticePlaceholder";
import { useToast } from "../../components/ui/ToastProvider";
import { errorText, loaderDisplayName } from "../../lib/formatters";
import { formatNumber } from "../../i18n/format";
import type { ResourceContext } from "./types";
import type { FittableInstance } from "./versionFits";
import "./discover.css";

const resourceTypes = ["mod", "resourcepack", "shader", "modpack"] as const;
const resourceIcons = { mod: Box, resourcepack: Layers3, shader: Sparkles, modpack: Package };

function instanceContextKey(instance: Instance) {
  return `${instance.id}\u0000${instance.versionId}`;
}

/**
 * Resolve every instance through the same `get_resource_context` command the
 * target planner uses, so loader profiles are matched by their vanilla base
 * game version and detected loader instead of their profile id and stored
 * loader. The cache is keyed by the instance list so it is fetched once per
 * instance and survives unrelated re-renders.
 */
function useInstanceContexts(instances: readonly Instance[]): Record<string, ResourceContext> {
  const [contexts, setContexts] = useState<Record<string, ResourceContext>>({});
  const cache = useRef<Record<string, ResourceContext>>({});
  const listKey = instances.map(instanceContextKey).join("\u0001");
  useEffect(() => {
    let current = true;
    const missing = instances.filter(instance => !cache.current[instanceContextKey(instance)]);
    if (!missing.length) {
      setContexts(cache.current);
      return;
    }
    void Promise.all(missing.map(async (instance) => {
      try {
        const context = await command<ResourceContext>("get_resource_context", { versionId: instance.versionId, instanceId: instance.id });
        cache.current[instanceContextKey(instance)] = context;
      } catch {
        // Metadata that cannot be resolved (the backend's metadataMissing) fits nothing.
      }
    })).then(() => {
      if (current) setContexts({ ...cache.current });
    });
    return () => { current = false; };
  }, [listKey]);
  return contexts;
}

export function DiscoverPage({ onDownloads }: { onDownloads?: () => void }) {
  const { t, i18n } = useTranslation();
  const { tier } = useMotionTier();
  const { data, selectedVersionId, selectedInstance, selectInstance, selectVersion } = useLauncher();
  const { play } = useOverture();
  const instanceContexts = useInstanceContexts(data.instances);
  const fittableInstances = useMemo<FittableInstance[]>(() => data.instances.map((instance) => {
    const context = instanceContexts[instanceContextKey(instance)];
    return { id: instance.id, name: instance.name, versionId: instance.versionId, gameVersion: context?.gameVersion, loader: context?.loader };
  }), [data.instances, instanceContexts]);
  const { notify } = useToast();
  const targetLabelId = useId();
  const sourceLabelId = useId();
  const [creating, setCreating] = useState(false);
  const discover = useDiscover({
    onNotice: (code, params) => {
      notify({ message: t("discover:notice." + code, params), kind: "success" });
      if (code === "resourceInstalledNew" || code === "resourceInstalledNewWithDependencies") {
        play({ id: "discover-resource-instance-" + Date.now(), kind: "instance-installed" });
      }
    },
    onFeedback: next => notify({ message: errorText(next.error.code, t, next.error.params), kind: next.kind,
      action: next.retry ? { label: t("common:actions.retry"), onClick: next.retry } : undefined }),
  });
  const {
    source, setSource, resourceType, setResourceType, query, setQuery, search, setSearch,
    sort, setSort, resources, loading, loadingMore, loadMore, loadMoreError, hasMore, total, focusId, clearFocus,
    stale, resultKey, error, selectedProject, details, detailsLoading, detailsError,
    versionsHasMore, versionsLoading, versionsError, loadMoreVersions,
    modpack, closeModpack, loadProject, closeProject, installProject, installed,
    targetFlow, closeTarget, installInto, createAndInstall, cancelInstall, context,
  } = discover;
  const resultsRef = useRef<HTMLElement>(null);
  useCardGlowContainer(resultsRef, tier === "full");
  useEffect(() => {
    if (!focusId) return;
    const card = [...(resultsRef.current?.querySelectorAll<HTMLElement>(".vx-project-card") ?? [])]
      .find(node => node.dataset.projectId === focusId);
    clearFocus();
    card?.focus({ preventScroll: true });
  }, [clearFocus, focusId, resources]);
  const createOpen = Boolean(modpack || creating);
  const lastModpack = useRef<typeof modpack>(undefined);
  if (createOpen) lastModpack.current = modpack;
  const displayedModpack = createOpen ? modpack : lastModpack.current;
  const targetName = selectedInstance?.name || (selectedVersionId ? t("discover:versionDirectoryTarget", { version: selectedVersionId }) : t("discover:versionDirectory"));
  const sortOptions = DISCOVER_SORTS[source].map(value => ({ value, label: t("discover:sort." + value) }));
  const reachableTotal = total !== undefined ? Math.min(total, DISCOVER_RESULT_LIMIT) : undefined;
  const countText = !loading && !error
    ? reachableTotal !== undefined
      ? t("discover:results.showingOf", { shown: formatNumber(resources.length, i18n.language), total: formatNumber(reachableTotal, i18n.language) })
      : t("discover:results.showing", { shown: formatNumber(resources.length, i18n.language) })
    : "";
  const activeFilters = [
    t("discover:filter.type", { value: t("discover:type." + resourceType) }),
    context?.gameVersion && resourceType !== "modpack" ? t("discover:filter.gameVersion", { value: context.gameVersion }) : "",
    resourceType === "mod" && context?.loader ? t("discover:filter.loader", { value: loaderDisplayName(context.loader, t) }) : "",
    t("discover:filter.sort", { value: t("discover:sort." + sort) }),
  ].filter(Boolean);

  async function installedWithOverture(versionId: string, instanceId?: string) {
    await installed(versionId, instanceId);
    setCreating(false);
    play({ id: "discover-instance-installed-" + (instanceId ?? versionId) + "-" + Date.now(), kind: "instance-installed", targetId: instanceId });
  }


  return (
    <PageShell className="vx-discover-page">
      <PageHeader title={t("discover:title")} description={t("discover:subtitle")} />
      <div className="vx-discover-workspace vx-workspace">
        <aside className="vx-discover-catalog" aria-label={t("discover:typeLabel")}>
          {resourceType === "modpack" ? (
            <div className="vx-discover-destination vx-panel" data-modpack="">
              <p className="vx-discover-destination__title"><Package size={ICON.md} aria-hidden="true" />{t("discover:modpackDestination.title")}</p>
              <p className="vx-discover-destination__note">{t("discover:modpackDestination.note")}</p>
            </div>
          ) : <div className="vx-discover-destination vx-panel">
            <div className="vx-discover-target">
              <span id={targetLabelId}><Download size={ICON.md} aria-hidden="true" />{t("discover:target")}</span>
              {/* The visible label names the trigger; aria-label still names the popup listbox. */}
              <Select aria-labelledby={targetLabelId} aria-label={t("discover:target")} value={selectedInstance?.id ?? ""} onChange={(id) => {
                if (id) selectInstance(id);
                else selectVersion(selectedVersionId);
              }} options={[
                { value: "", label: t("discover:versionDirectory"), metadata: selectedVersionId },
                ...data.instances.map((instance) => ({ value: instance.id, label: instance.name, metadata: instance.versionId })),
              ]} />
            </div>
            <dl className="vx-discover-context">
              <div><dt>{t("library:version")}</dt><dd>{context?.gameVersion || "—"}</dd></div>
              <div><dt>{t("library:loader")}</dt><dd>{context ? loaderDisplayName(context.loader, t) : "—"}</dd></div>
            </dl>
            {!selectedVersionId ? <Button variant="secondary" onClick={() => setCreating(true)}>{t("library:createInstance")}</Button> : null}
            {resourceType === "shader" ? <p className="vx-install-target__warning" role="note">{t("discover:installTarget.shaderWarning")}</p> : null}
          </div>}
          <div className="vx-discover-source"><span id={sourceLabelId}>{t("discover:source")}</span>
            <Select
              aria-labelledby={sourceLabelId}
              aria-label={t("discover:source")}
              value={source}
              onChange={(v) => setSource(v as typeof source)}
              options={[
                { value: "modrinth", label: "Modrinth" },
                { value: "curseforge", label: "CurseForge" },
              ]}
            />
          </div>
          <Segmented className="vx-discover-types" semantic="tabs" orientation="vertical"
            label={t("discover:typeLabel")} value={resourceType} onChange={setResourceType}
            idPrefix="discover-type" panelId="discover-results"
            options={resourceTypes.map((value) => {
              const Icon = resourceIcons[value];
              return { value, icon: <Icon size={ICON.md} aria-hidden="true" />, label: t("discover:type." + value) };
            })} />
        </aside>
        <section ref={resultsRef} className="vx-discover-results vx-panel" id="discover-results" role="tabpanel" aria-labelledby={"discover-type-" + resourceType}>
          <div className="vx-discover-search-lens">
            <form className="vx-discover-search" onSubmit={(event) => { event.preventDefault(); setSearch(query.trim()); }} role="search">
              <Search size={ICON.lg} aria-hidden="true" />
              <input type="search" aria-label={t("discover:search")} value={query} onChange={(event) => setQuery(event.target.value)} placeholder={t("discover:searchPlaceholder")} />
              <Button variant="primary" type="submit">{t("common:actions.search")}</Button>
            </form>
          </div>
          <div className="vx-discover-toolbar">
            <label className="vx-discover-sort">
              <span>{t("discover:sortLabel")}</span>
              <Select aria-label={t("discover:sortLabel")} value={sort} onChange={(value) => setSort(value as DiscoverSort)} options={sortOptions} />
            </label>
          </div>
          <div className="vx-discover-results-heading">
            <h2>{t("discover:type." + resourceType)}</h2>
            {countText ? (
              <div className="vx-discover-results-summary">
                <span className="vx-discover-count" aria-live="polite">{countText}</span>
                <ul className="vx-discover-active-filters" aria-label={t("discover:filtersLabel")}>
                  {activeFilters.map(filter => <li key={filter}>{filter}</li>)}
                </ul>
              </div>
            ) : null}
          </div>
          <LoadingStatus active={loading} visuallyHidden={loading && resources.length === 0} className="vx-discover-feedback">{t("common:status.loading")}</LoadingStatus>
          <LatticePlaceholder active={loading && resources.length === 0} rows={4} variant="media" />
          {error ? <ErrorBanner className="vx-discover-error" message={errorText(error, t)}
            actions={<Button size="sm" onClick={() => setSearch(search)} disabled={loading}>{t("common:actions.retry")}</Button>} /> : null}
          {!loading && !error && resources.length === 0 ? <EmptyState graphic="blueprint" title={t("discover:noResults")} description={t("discover:noResultsDescription")} /> : null}
          <SectionPanel selectionKey={resultKey} className="vx-project-grid" aria-busy={loading} inert={loading || stale}>
            {resources.map((project) => <ProjectCard key={source + "-" + project.project_id} project={project} targetName={targetName} gameVersion={context?.gameVersion} targetLoader={context ? context.loader : undefined} instances={fittableInstances} selected={selectedProject?.project_id === project.project_id} onOpen={() => void loadProject(project)} onInstall={() => void installProject(project)} />)}
          </SectionPanel>
          {!loading && !error && resources.length && (hasMore || loadMoreError) ? (
            <div className="vx-discover-load-more">
              {hasMore ? <Button variant="secondary" onClick={() => void loadMore()} disabled={loadingMore}>
                {loadingMore ? t("common:status.loading") : t("discover:loadMore")}
              </Button> : null}
              {loadMoreError ? <ErrorBanner className="vx-discover-error" message={errorText(loadMoreError, t)}
                actions={<Button size="sm" onClick={() => void loadMore()} disabled={loadingMore}>{t("common:actions.retry")}</Button>} /> : null}
            </div>
          ) : null}
        </section>
      </div>
      <ProjectDetailsDrawer source={source} project={selectedProject} details={details} loading={detailsLoading} error={detailsError ? errorText(detailsError, t) : ""} targetName={targetName} hasTarget={Boolean(selectedVersionId)} instances={fittableInstances} versionsHasMore={versionsHasMore} versionsLoading={versionsLoading} versionsError={versionsError} onLoadMoreVersions={() => void loadMoreVersions()} onInstall={() => selectedProject && installProject(selectedProject)} onInstallVersion={versionId => { if (selectedProject) void installProject(selectedProject, versionId); }} onClose={closeProject} />
      <InstallTargetDialog flow={targetFlow} onClose={closeTarget} onInstall={installInto} onCreate={createAndInstall} onCancel={cancelInstall}
        onCreateInstance={() => setCreating(true)} onDownloads={onDownloads} />
      <CreateInstanceDialog
        project={displayedModpack?.project}
        source={displayedModpack?.source}
        open={createOpen} onOpenChange={(open) => { if (!open) { closeModpack(); setCreating(false); } }}
        onInstalled={installedWithOverture} onDownloads={onDownloads} />
    </PageShell>
  );
}
