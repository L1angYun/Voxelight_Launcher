import { useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowLeft, Box, Folder, Layers3, Lock, Package, Sparkles, Star } from "lucide-react";
import { command, type Instance, type ResourceProject } from "../../lib/launcher";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { useOverture } from "../../visual/overture/OvertureProvider";
import { Button } from "../../components/ui/Button";
import { useCardGlowContainer } from "../../components/ui/CardGlow";
import { Chip } from "../../components/ui/Chip";
import { Select } from "../../components/ui/Select";
import { EmptyState } from "../../components/ui/Feedback";
import { ErrorBanner } from "../../components/ui/ErrorSurface";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { Collapse } from "../../components/ui/Collapse";
import { LoadingSwap } from "../../components/ui/LoadingSwap";
import { Notice } from "../../components/ui/Notice";
import { PageHeader, PageShell } from "../../components/ui/PageShell";
import { PageToolbar } from "../../components/ui/PageToolbar";
import { Rail, Workspace } from "../../components/ui/Workspace";
import { SectionHeading } from "../../components/ui/SectionHeading";
import { SearchField } from "../../components/ui/SearchField";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { Segmented } from "../../components/ui/Segmented";
import { InstanceIcon } from "../../components/InstanceIcon";
import { LatticePlaceholder } from "../../visual/lattice/LatticePlaceholder";
import { ICON } from "../../design/icons";
import { useMotionTier } from "../../design/useMotionTier";
import { useToast } from "../../components/ui/ToastProvider";
import { formatNumber } from "../../i18n/format";
import { errorText, loaderDisplayName } from "../../lib/formatters";
import { QueueDock } from "./QueueDock";
import { useQueueFlight } from "./useQueueFlight";
import { queueItem } from "./installQueue";
import { ProjectCard } from "./ProjectCard";
import { ProjectDetailsDrawer } from "./ProjectDetailsDrawer";
import { ModSupportDialog } from "./ModSupportDialog";
import { CreateInstanceDialog } from "../library/CreateInstanceDialog";
import { DISCOVER_PAGE_SIZE, DISCOVER_RESULT_LIMIT, useDiscover, type DiscoverLoaderFilter, type DiscoverSort } from "./useDiscover";
import { InstallTargetDialog } from "./InstallTargetDialog";
import { useInstanceProfileRevision } from "../../lib/useInstanceGameVersion";
import type { ResourceContext } from "./types";
import { MOD_LOADERS, modLoader, type FittableInstance } from "./versionFits";
import "./discover.css";
import "./queue.css";

const resourceTypes = ["modpack", "mod", "resourcepack", "shader"] as const;
const resourceIcons = { mod: Box, resourcepack: Layers3, shader: Sparkles, modpack: Package };

function instanceContextKey(instance: Instance) {
  return JSON.stringify([instance.id, instance.versionId, instance.loader, instance.loaderVersion]);
}

/** The last folder segment is the chip label; the full path stays in the tooltip. */
function folderName(path: string) {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}

/**
 * Resolve every instance through the same `get_resource_context` command the
 * target planner uses, so loader profiles are matched by their vanilla base
 * game version and detected loader instead of their profile id and stored
 * loader. The cache is keyed by the instance list so it is fetched once per
 * instance and survives unrelated re-renders.
 */
function useInstanceContexts(instances: readonly Instance[]): Record<string, ResourceContext> {
  const revision = useInstanceProfileRevision();
  const [cache, setCache] = useState<{ revision: number; contexts: Record<string, ResourceContext> }>();
  const contexts = cache?.revision === revision ? cache.contexts : {};
  const listKey = instances.map(instanceContextKey).join("\u0001");
  useEffect(() => {
    let current = true;
    const next: Record<string, ResourceContext> = {};
    void Promise.all(instances.map(async (instance) => {
      const key = instanceContextKey(instance);
      try {
        next[key] = contexts[key] ?? await command<ResourceContext>("get_resource_context", { versionId: instance.versionId, instanceId: instance.id });
      } catch {
        // Metadata that cannot be resolved (the backend's metadataMissing) fits nothing.
      }
    })).then(() => {
      if (current) setCache({ revision, contexts: next });
    });
    return () => { current = false; };
  }, [listKey, revision]);
  return contexts;
}

export function DiscoverPage({ boundInstanceId, onOpenInstance, onOpenSettings, onDownloads }: {
  boundInstanceId?: string;
  onOpenInstance?: (instanceId: string, tab?: "overview" | "content" | "worlds" | "logs" | "settings") => void;
  onOpenSettings?: () => void;
  onDownloads?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const { tier } = useMotionTier();
  const { data, manifest, selectedVersionId, selectedInstance, selectInstance } = useLauncher();
  const { play } = useOverture();
  const instanceContexts = useInstanceContexts(data.instances);
  const boundInstance = boundInstanceId ? data.instances.find(instance => instance.id === boundInstanceId) : undefined;
  const fittableInstances = useMemo<FittableInstance[]>(() => data.instances.map((instance) => {
    const itemContext = instanceContexts[instanceContextKey(instance)];
    return { id: instance.id, name: instance.name, versionId: instance.versionId, gameVersion: itemContext?.gameVersion, loader: itemContext?.loader };
  }), [data.instances, instanceContexts]);
  const { notify } = useToast();
  const targetHeadingId = useId();
  const versionLabelId = useId();
  const loaderLabelId = useId();
  const loaderHintId = useId();
  const [creating, setCreating] = useState(false);
  const [curseforgeConfigured, setCurseforgeConfigured] = useState<boolean | undefined>(undefined);
  const discover = useDiscover({
    boundInstance, boundInstanceId,
    instances: fittableInstances,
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
    stale, resultKey, filters, matchedTarget, error, selectedProject, details, detailsLoading, detailsError,
    versionsHasMore, versionsLoading, versionsError, loadMoreVersions,
    modpack, closeModpack, loadProject, closeProject, installProject, installed,
    targetFlow, closeTarget, installInto, createAndInstall, cancelInstall, context,
    matchInstance, setMatchInstance, gameVersion, setGameVersion, setLoader, clearFilters,
    installingKey, isLanded, isInstalled,
  } = discover;
  const { queue, favoritesOnly, setFavoritesOnly, saved, favorite } = discover;
  const flight = useQueueFlight(queue, tier === "full");
  const queued = new Set(queue.items.map(item => item.key));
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
  const targetInstance = boundInstance ?? selectedInstance;
  const targetVersionId = boundInstance?.versionId ?? selectedVersionId;
  const targetName = targetInstance?.name || (targetVersionId ? t("discover:versionDirectoryTarget", { version: context?.gameVersion ?? targetVersionId }) : t("discover:versionDirectory"));
  const sortOptions = discover.sorts.map(value => ({ value, label: t("discover:sort." + value) }));
  const reachableTotal = total !== undefined ? Math.min(total, DISCOVER_RESULT_LIMIT) : undefined;
  const countText = !loading && !error
    ? reachableTotal !== undefined
      ? t("discover:results.count", { shown: formatNumber(resources.length, i18n.language), total: formatNumber(reachableTotal, i18n.language) })
      : resources.length ? t("discover:results.showing", { shown: formatNumber(resources.length, i18n.language) }) : ""
    : "";
  const filterSummary = [filters?.gameVersion, filters?.loader && loaderDisplayName(filters.loader, t)].filter(Boolean).join(" + ");
  const supportsLoader = resourceType === "mod";
  const browseAllVersions = supportsLoader && matchInstance && !boundInstanceId && !boundInstance;
  const matchRef = useRef<HTMLInputElement>(null);
  const [support, setSupport] = useState<{ project: ResourceProject; key: string }>();
  const supportProject = support && supportsLoader && !stale && support.key === resultKey && resources.includes(support.project)
    ? support.project : undefined;
  useEffect(() => {
    if (support && !supportProject) setSupport(undefined);
  }, [support, supportProject]);
  function showSupport(project: ResourceProject) {
    if (supportsLoader && project.project_type === "mod" && discover.canUseProject(project)) {
      setSupport({ project, key: resultKey });
    }
  }
  const loader = supportsLoader ? discover.loader : "";
  const chips = matchInstance || resourceType === "modpack" ? [] : [
    gameVersion ? t("discover:filter.gameVersion", { value: gameVersion }) : "",
    loader ? t("discover:filter.loader", { value: loaderDisplayName(loader, t) }) : "",
  ].filter(Boolean);
  const contextLoader = context ? (context.loader ?? "vanilla") : "";
  const shownGameVersion = matchInstance ? context?.gameVersion ?? "" : gameVersion;
  const shownLoader = supportsLoader && matchInstance ? modLoader(contextLoader) : loader;
  // `get_resource_context` resolves to a context or rejects; a missing answer
  // still leaves the browsing UI usable instead of dereferencing nothing.
  const vanillaTarget = resourceType === "mod" && context != null && !modLoader(context.loader);
  // A page of skipped hits is not the end of the source's results.
  const empty = !loading && !error && !resources.length && !hasMore;
  const emptyFavorites = empty && favoritesOnly && !saved?.length;
  const filtered = Boolean(filters?.gameVersion || filters?.loader);
  // Matching a vanilla instance can find no mods at all: the empty state says
  // why and how to go on, instead of "nothing found" beside a loader notice.
  const vanillaEmpty = empty && !favoritesOnly && vanillaTarget && matchInstance;
  const headingActions = (
    <div className="vx-discover-heading__actions">
      {vanillaTarget && !vanillaEmpty ? <Notice className="vx-discover-vanilla" tone="info" live="off">{t("discover:vanillaNotice")}</Notice> : null}
      {chips.length ? <SectionPanel selectionKey={loader} className="vx-discover-heading__chips">{chips.map(chip => <Chip key={chip} label={chip} />)}</SectionPanel> : null}
      <Button variant="ghost" size="sm" aria-pressed={favoritesOnly} className="vx-queue-favorites"
        icon={<Star fill={favoritesOnly ? "currentColor" : "none"} />} onClick={() => setFavoritesOnly(!favoritesOnly)}>
        {t("discover:queue.favorites")}{saved?.length ? " " + saved.length : ""}
      </Button>
    </div>
  );
  const availableTypes = boundInstance ? resourceTypes.filter(value => value !== "modpack") : resourceTypes;
  const trimmedQuery = query.trim();

  function clearSearchAndFilters() {
    setQuery("");
    setSearch("");
    if (resourceType !== "modpack") clearFilters();
  }

  useEffect(() => {
    let current = true;
    void command<{ curseforgeConfigured?: boolean; curseforgeBuiltin?: boolean }>("get_service_status").then(value => {
      // CurseForge works with the user's own key or the key built into official
      // builds; `curseforgeConfigured` alone is only the user's saved key.
      if (current && typeof value?.curseforgeConfigured === "boolean")
        setCurseforgeConfigured(value.curseforgeConfigured || value.curseforgeBuiltin === true);
    }).catch(() => {});
    return () => { current = false; };
  }, []);
  useEffect(() => {
    if (curseforgeConfigured === false && source === "curseforge") setSource("modrinth");
  }, [curseforgeConfigured, setSource, source]);
  useEffect(() => {
    if (boundInstance && resourceType === "modpack") setResourceType("mod");
  }, [boundInstance, resourceType, setResourceType]);
  // Typing searches after a 300ms pause; Enter and the trailing button search at once.
  useEffect(() => {
    const next = query.trim();
    if (next === search) return;
    const timer = window.setTimeout(() => setSearch(next), 300);
    return () => window.clearTimeout(timer);
  }, [query, search, setSearch]);

  const versionOptions = useMemo(() => {
    const options = [{ value: "", label: t("discover:anyVersion") }];
    const seen = new Set([""]);
    for (const version of manifest?.versions ?? []) {
      if (seen.has(version.id)) continue;
      seen.add(version.id);
      options.push({ value: version.id, label: version.id });
    }
    // A file can name a snapshot or an older release outside the local manifest.
    for (const value of [context?.gameVersion, gameVersion]) {
      if (!value || seen.has(value)) continue;
      seen.add(value);
      options.push({ value, label: value });
    }
    return options;
  }, [context?.gameVersion, gameVersion, manifest?.versions, t]);
  const loaderOptions = [
    { value: "", label: t("discover:anyLoader") },
    ...MOD_LOADERS.map(value => ({ value, label: loaderDisplayName(value, t) })),
  ];
  const instanceOptions = data.instances.map((instance) => {
    const resolved = instanceContexts[instanceContextKey(instance)];
    const loaderName = loaderDisplayName(resolved?.loader ?? instance.loader, t);
    return {
      value: instance.id,
      label: instance.name,
      metadata: `${resolved?.gameVersion ?? instance.versionId}  ${loaderName}`,
      icon: <InstanceIcon instance={instance} />,
    };
  });

  function installedWithOverture(versionId: string, instanceId?: string) {
    installed();
    play({ id: "discover-instance-installed-" + (instanceId ?? versionId) + "-" + Date.now(), kind: "instance-installed", targetId: instanceId });
  }

  const boundBanner = boundInstance ? (
    <div className="vx-discover-bound">
      <Button variant="ghost" size="sm" icon={<ArrowLeft size={ICON.sm} />} title={t("discover:backTo", { name: boundInstance.name })}
        onClick={() => onOpenInstance?.(boundInstance.id, "content")}>
        {t("discover:backTo", { name: boundInstance.name })}
      </Button>
      <span className="vx-discover-bound__icon"><InstanceIcon instance={boundInstance} /></span>
      <span className="vx-discover-bound__title" title={t("discover:browsingFor", { name: boundInstance.name })}>{t("discover:browsingFor", { name: boundInstance.name })}</span>
      <Chip className="vx-discover-bound__folder" title={boundInstance.gameDirectory} label={<><Folder size={ICON.sm} aria-hidden="true" />{folderName(boundInstance.gameDirectory)}</>} />
      <span className="vx-discover-bound__lock"><Lock size={ICON.sm} aria-hidden="true" />{t("discover:locked")}</span>
    </div>
  ) : null;
  const searchField = (
    <form role="search" className="vx-discover-search-form" onSubmit={(event) => { event.preventDefault(); setSearch(trimmedQuery); }}>
      <SearchField
        size="lg"
        label={t("discover:search")}
        placeholder={t("discover:searchPlaceholder")}
        value={query}
        onChange={setQuery}
        onSubmit={() => setSearch(trimmedQuery)}
        trailing={<Button type="submit" variant="ghost" size="sm">{t("common:actions.search")}</Button>}
      />
    </form>
  );
  const targetControl = boundInstance ? (
    <div className="vx-discover-current" role="group" aria-label={t("discover:installTo")}>
      <InstanceIcon instance={boundInstance} />
      <span className="vx-discover-current__copy">
        <strong>{boundInstance.name}</strong>
        <small>{[context?.gameVersion ?? boundInstance.versionId, loaderDisplayName(contextLoader || boundInstance.loader, t)].filter(Boolean).join("  ")}</small>
      </span>
      <Lock size={ICON.sm} aria-hidden="true" />
    </div>
  ) : resourceType === "modpack" ? (
    <div className="vx-discover-modpack-target">
      <p><Package size={ICON.md} aria-hidden="true" /><strong>{t("discover:modpackDestination.title")}</strong></p>
      <small>{t("discover:modpackDestination.note")}</small>
    </div>
  ) : (
    <div className="vx-discover-target">
      <Select aria-labelledby={targetHeadingId} aria-label={t("discover:installTo")} value={selectedInstance?.id ?? ""} disabled={queue.installing} onChange={(id) => {
        if (!queue.installing && id !== (selectedInstance?.id ?? "")) selectInstance(id || undefined);
      }} options={[
        { value: "", label: t("discover:chooseWhenInstalling") },
        ...instanceOptions,
      ]} />
      <label className="vx-discover-match">
        <input ref={matchRef} type="checkbox" checked={matchInstance} disabled={!targetVersionId} onChange={(event) => setMatchInstance(event.target.checked)} />
        <span>{t(!selectedInstance && targetVersionId ? "discover:matchVersion" : "discover:matchInstance")}</span>
      </label>
    </div>
  );

  return (
    <PageShell className="vx-discover-page">
      <PageHeader title={t("discover:title")} description={t("discover:subtitle")} />
      {boundBanner}
      <PageToolbar className="vx-discover-toolbar" search={searchField}
        filters={<Select className="vx-discover-sort" aria-label={t("discover:sortLabel")} value={sort} onChange={(value) => setSort(value as DiscoverSort)} options={sortOptions} />} />
      <Workspace className="vx-discover-workspace">
        <Rail className="vx-discover-rail" label={t("discover:railLabel")}>
          <section className="vx-discover-rail-block">
            <SectionHeading id={targetHeadingId} variant="overline" title={t("discover:installTo")} />
            <SectionPanel selectionKey={resourceType === "modpack" ? "new" : "existing"} order={resourceType === "modpack" ? 0 : 1} axis="y" boxed>
              {targetControl}
            </SectionPanel>
            {browseAllVersions ?
              <Button data-mod-browse-all variant="ghost" size="sm" title={t("discover:support.browseHint")} onClick={() => {
                clearFilters();
                matchRef.current?.focus({ preventScroll: true });
              }}>
                {t("discover:support.browse")}
              </Button> : null}
          </section>
          <div className="vx-discover-rail-rule" role="presentation" />
          <section className="vx-discover-rail-block">
            <SectionHeading variant="overline" title={t("discover:source")} />
            <Segmented className="vx-discover-source" semantic="toggle" fill label={t("discover:source")} value={source} onChange={(value) => setSource(value as typeof source)}
              options={[
                { value: "modrinth", label: "Modrinth" },
                { value: "curseforge", label: "CurseForge", disabled: curseforgeConfigured === false },
              ]} />
            {curseforgeConfigured === false ? <div className="vx-discover-source-hint">
              <p>{t("discover:sourceMissing")}
                {onOpenSettings ? <>{" "}<button type="button" className="vx-discover-source-hint__link"
                  onClick={onOpenSettings}>{t("discover:openSettings")}</button></> : null}
              </p>
            </div> : null}
          </section>
          <div className="vx-discover-rail-rule" role="presentation" />
          <section className="vx-discover-rail-block">
            <SectionHeading variant="overline" title={t("discover:typeLabel")} />
            <Segmented className="vx-discover-types" semantic="tabs" orientation="vertical"
              label={t("discover:typeLabel")} value={resourceType} onChange={setResourceType}
              idPrefix="discover-type" panelId="discover-results"
              options={availableTypes.map((value) => {
                const Icon = resourceIcons[value];
                const count = value === resourceType && reachableTotal !== undefined ? formatNumber(reachableTotal, i18n.language) : undefined;
                return {
                  value,
                  icon: <Icon size={ICON.md} aria-hidden="true" />,
                  label: <>{t("discover:type." + value)}{count ? <span className="vx-discover-type-count">{count}</span> : null}</>,
                };
              })} />
            {/* Below the types, so choosing one never moves the others from under the pointer. */}
            <Collapse open={resourceType === "shader" && !boundInstance}>
              <p className="vx-discover-warning" role="note">{t("discover:installTarget.shaderWarning")}</p>
            </Collapse>
          </section>
          <Collapse open={resourceType !== "modpack"}>
            <div className="vx-discover-rail-rule" role="presentation" />
            <section className="vx-discover-rail-block">
              <SectionHeading variant="overline" title={t("discover:filterTitle")} />
              <div className="vx-discover-filter">
                <span id={versionLabelId}>{t("discover:installTarget.gameVersion")}</span>
                <Select aria-labelledby={versionLabelId} aria-label={t("discover:installTarget.gameVersion")} value={shownGameVersion} disabled={matchInstance}
                  onChange={setGameVersion} options={versionOptions} />
              </div>
              <div className="vx-discover-filter">
                <span id={loaderLabelId}>{t("library:loader")}</span>
                {discover.loaderNeedsVersion ? <span className="sr-only" id={loaderHintId}>{t("discover:loaderNeedsVersion")}</span> : null}
                <Select aria-labelledby={loaderLabelId} aria-label={t("library:loader")} value={shownLoader}
                  disabled={matchInstance || !supportsLoader || discover.loaderNeedsVersion}
                  triggerTitle={discover.loaderNeedsVersion ? t("discover:loaderNeedsVersion") : undefined}
                  aria-describedby={discover.loaderNeedsVersion ? loaderHintId : undefined}
                  onChange={(value) => setLoader(value as DiscoverLoaderFilter)} options={loaderOptions} />
              </div>
              {boundInstance || browseAllVersions ? null : <Button variant="ghost" size="sm" disabled={!matchInstance && !gameVersion && !loader} onClick={clearFilters}>{t("discover:clearFilters")}</Button>}
            </section>
          </Collapse>
        </Rail>
        <section ref={resultsRef} data-has-queue={queue.items.length > 0 || undefined} className="vx-discover-results" id="discover-results" role="tabpanel" aria-labelledby={"discover-type-" + resourceType}>
          <SectionHeading className="vx-discover-heading" as="h2" title={t("discover:type." + resourceType)}
            count={countText || undefined} actions={headingActions} />
          <Collapse open={Boolean(error)}>
            {error ? <ErrorBanner className="vx-discover-error" message={error === "profileUnavailable" ? t("discover:installTarget.reason.metadataMissing") : errorText(error, t)}
              actions={<>
                <Button size="sm" onClick={() => setSearch(search)} disabled={loading}>{t("common:actions.retry")}</Button>
                {error !== "profileUnavailable" && onOpenSettings ? <Button size="sm" variant="ghost" onClick={onOpenSettings}>{t("discover:openProxySettings")}</Button> : null}
              </>} /> : null}
          </Collapse>
          <Collapse open={Boolean(error) && resources.length > 0}>
            <p className="vx-discover-earlier" role="status">{t("discover:results.earlier")}</p>
          </Collapse>
          <LoadingStatus active={loading} visuallyHidden>{t("common:status.loading")}</LoadingStatus>
          {vanillaEmpty ? <EmptyState graphic="blueprint" title={t("discover:vanillaEmpty.title")}
            description={boundInstance ? t("discover:vanillaEmpty.descriptionBound") : t("discover:vanillaEmpty.description")}
            action={boundInstance ? undefined : <div className="vx-action-row">
              <Button variant="secondary" size="sm" onClick={clearSearchAndFilters}>{t("discover:vanillaEmpty.browseAll")}</Button>
            </div>} /> : null}
          {emptyFavorites ? <EmptyState graphic="blueprint"
            title={t("discover:queue.noFavorites")} description={t("discover:queue.favoritesHint")}
            action={<Button size="sm" onClick={() => setFavoritesOnly(false)}>{t("discover:queue.browse")}</Button>} /> : null}
          {empty && !emptyFavorites && !vanillaEmpty ? <EmptyState graphic="blueprint"
            title={trimmedQuery ? t("discover:noResultsFor", { query: trimmedQuery }) : t("discover:noResults")}
            description={trimmedQuery ? t("discover:noResultsDescriptionQuery") : t("discover:noResultsDescription")}
            action={<div className="vx-action-row">
              {trimmedQuery || (filtered && !matchInstance)
                ? <Button variant="secondary" size="sm" onClick={clearSearchAndFilters}>{t("discover:clearFilters")}</Button>
                : filtered && matchInstance && !boundInstance
                  ? <Button variant="secondary" size="sm" onClick={clearFilters}>{t("discover:noResultsUnmatch")}</Button>
                  : null}
              {!favoritesOnly && onOpenSettings ? <Button variant="ghost" size="sm" onClick={onOpenSettings}>{t("discover:openDownloadSettings")}</Button> : null}
            </div>} /> : null}
          {/* The skeleton shares the list's grid cell and top edge; when the rows
              arrive it dissolves over them while they slide in one by one. */}
          <LoadingSwap loading={loading && resources.length === 0}
            placeholder={<LatticePlaceholder className="vx-discover-skeleton" active rows={6} variant="media" />}>
            <SectionPanel selectionKey={resultKey} order={resources.length ? resourceTypes.indexOf(resourceType) : undefined} axis="y" rows
              className="vx-project-grid vx-row-arrive" aria-busy={loading} inert={loading || stale}>
              {resources.map((project) => {
                const key = `${source}:${project.project_id}`;
                const added = Boolean(boundInstance) && isInstalled(project);
                const entry = queueItem(project, source, resourceType);
                return <ProjectCard key={source + "-" + project.project_id} project={project} targetName={targetName} instances={fittableInstances}
                  filterSummary={filterSummary} gameVersion={matchedTarget?.gameVersion} targetLoader={matchedTarget?.loader}
                  selected={selectedProject?.project_id === project.project_id} bound={Boolean(boundInstance)} added={added} installing={installingKey === key} landed={isLanded(project)}
                  waiting={installingKey !== undefined && installingKey !== key}
                  favorite={saved?.some(item => item.project_id === project.project_id)} onFavorite={() => favorite(project)}
                  queued={queued.has(key)} onQueue={!entry ? undefined : button => {
                    if (queue.busy || !discover.canUseProject(project)) return;
                    if (!queue.instance) { notify({ message: t("discover:queue.choose"), kind: "info" }); return; }
                    const art = button.closest("article")?.querySelector<HTMLElement>(".vx-project-card__art");
                    if (art && !queued.has(key)) flight.start(key, art);
                    queue.toggle(entry);
                  }}
                  onShowSupport={supportsLoader ? () => showSupport(project) : undefined}
                  onOpen={() => void loadProject(project)} onInstall={() => void installProject(project)} />;
              })}
            </SectionPanel>
          </LoadingSwap>
          {/* A page whose projects were all filtered out still has a next one. */}
          {resources.length || (hasMore && !loading) ? (
            <div className="vx-discover-load-more">
              {hasMore ? <Button variant="secondary" onClick={() => void loadMore()} disabled={loadingMore}>
                {loadingMore ? t("common:status.loading") : t("discover:loadMore", { count: DISCOVER_PAGE_SIZE })}
              </Button> : null}
              <Collapse open={Boolean(loadMoreError)}>
                {loadMoreError ? <ErrorBanner className="vx-discover-error" message={errorText(loadMoreError, t)}
                  actions={<Button size="sm" onClick={() => void loadMore()} disabled={loadingMore}>{t("common:actions.retry")}</Button>} /> : null}
              </Collapse>
              {!error && resources.length ? <p className="vx-discover-load-more__count">
                {total !== undefined
                  ? t("discover:results.count", { shown: formatNumber(resources.length, i18n.language), total: formatNumber(Math.min(total, DISCOVER_RESULT_LIMIT), i18n.language) })
                  : t("discover:results.showing", { shown: formatNumber(resources.length, i18n.language) })}
              </p> : null}
            </div>
          ) : null}
        </section>
      </Workspace>
      <ProjectDetailsDrawer source={source} project={selectedProject} details={details} loading={detailsLoading}
        error={detailsError ? errorText(detailsError, t) : ""} targetName={targetName} targetKind={targetInstance ? "instance" : targetVersionId ? "version" : undefined} targetFixed={Boolean(boundInstance)}
        instances={fittableInstances} versionsHasMore={versionsHasMore} versionsLoading={versionsLoading} versionsError={versionsError}
        added={selectedProject ? Boolean(boundInstance) && isInstalled(selectedProject) : false} waiting={installingKey !== undefined}
        onShowSupport={supportsLoader && selectedProject ? () => showSupport(selectedProject) : undefined}
        onLoadMoreVersions={() => void loadMoreVersions()} onRetry={() => selectedProject && void loadProject(selectedProject)} onInstall={() => selectedProject && installProject(selectedProject)}
        onInstallVersion={versionId => { if (selectedProject) void installProject(selectedProject, versionId); }} onClose={closeProject} />
      <ModSupportDialog source={source} project={supportProject} instances={fittableInstances} onClose={() => setSupport(undefined)}
        onApply={boundInstanceId ? undefined : (version, selectedLoader, rows) => {
          if (!supportProject || !discover.canUseProject(supportProject)) return;
          setSupport(undefined);
          discover.applyModFilter(version, selectedLoader, { project: supportProject, rows });
        }} />
      <InstallTargetDialog flow={targetFlow} boundInstanceId={boundInstance?.id} onClose={closeTarget} onInstall={installInto} onCreate={createAndInstall} onCancel={cancelInstall}
        onCreateInstance={() => setCreating(true)} onDownloads={onDownloads} />
      <CreateInstanceDialog
        project={displayedModpack?.project}
        source={displayedModpack?.source}
        open={createOpen} onOpenChange={(open) => { if (!open) { closeModpack(); setCreating(false); } }}
        onInstalled={installedWithOverture} onDownloads={onDownloads} />
      <QueueDock queue={queue} flight={flight} />
    </PageShell>
  );
}
