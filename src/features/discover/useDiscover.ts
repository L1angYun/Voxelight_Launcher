import { useCallback, useEffect, useRef, useState } from "react";
import { useInstallQueue } from "./useInstallQueue";
import { MOTION } from "../../design/motion";
import { command, type Instance, type ResourceProject } from "../../lib/launcher";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { useInstanceProfileRevision } from "../../lib/useInstanceGameVersion";
import { normalizeError, type LauncherError } from "../../lib/errors";
import { withModSupport } from "./modSupport";
import type { DiscoverType, ModSupportRow, ResourceContext, ResourceCreateRequest, ResourceInstallResult, ResourceInstanceResult, ResourceProjectDetails, ResourceSource, ResourceTargetFlow, ResourceTargetPlan, ResourceTaskTarget, ResourceVersionPage, TargetRow } from "./types";
import { matchesProjectFilters, modLoader, projectTargetFit, type FittableInstance } from "./versionFits";

const targetErrors = new Set(["resource.loaderRequired", "resource.noCompatibleVersion", "resource.versionMissing"]);

/** One search request; the backend caps limits at 50. */
const SEARCH_PAGE_SIZE = 20;
/** The row count the results footer offers in "Show 20 more". */
export const DISCOVER_PAGE_SIZE = SEARCH_PAGE_SIZE;
/** Both sources index at most this many search results. */
export const DISCOVER_RESULT_LIMIT = 10_000;

export type DiscoverSort =
  | "relevance" | "downloads" | "follows" | "newest" | "updated"
  | "featured" | "popularity" | "name";

/**
 * One logical sort list per source. `downloads` and `updated` mean the same
 * order on both sources, so they survive a source switch instead of being
 * reset to the default.
 */
export const DISCOVER_SORTS: Record<ResourceSource, readonly DiscoverSort[]> = {
  modrinth: ["relevance", "downloads", "follows", "newest", "updated"],
  curseforge: ["downloads", "updated", "featured", "popularity", "name"],
};
// Session favorites have titles and download counts but no source ranking or dates.
const FAVORITE_SORTS: readonly DiscoverSort[] = ["downloads", "name"];
export const DEFAULT_SORT: Record<ResourceSource, DiscoverSort> = {
  modrinth: "relevance",
  curseforge: "downloads",
};

interface SearchPage { hits: ResourceProject[]; totalHits?: number; nextOffset?: number }
interface SearchFilters { gameVersion?: string; loader?: string; gameVersionOnly?: boolean }
interface DiscoverResult {
  key: string;
  source?: ResourceSource;
  items: ResourceProject[];
  total?: number;
  /** The raw index after the hits the source returned, not the shown count. */
  nextOffset?: number;
  hasMore: boolean;
  /** Only a search locked to a named instance can claim a fit for that instance. */
  matchedTarget?: ResourceContext;
  /** The same effective filters drive the first request, subsequent pages and row labels. */
  filters?: SearchFilters;
}

function searchFilters(source: ResourceSource, type: DiscoverType, gameVersion?: string, loader?: string | null): SearchFilters {
  return {
    // A modpack brings its own game version and loader.
    gameVersion: type === "modpack" ? undefined : gameVersion || undefined,
    loader: type === "mod" ? modLoader(loader) || undefined : undefined,
    ...(source === "modrinth" && type === "mod" && loader?.toLowerCase() === "optifine"
      ? { gameVersionOnly: true } : {}),
  };
}

async function fetchSearchPage({ source, ...args }: SearchFilters & {
  source: ResourceSource;
  query: string;
  resourceType: DiscoverType;
  sort: DiscoverSort;
  offset: number;
  limit: number;
}): Promise<SearchPage> {
  return source === "modrinth"
    ? command<SearchPage>("search_modrinth", args)
    : command<SearchPage>("search_curseforge", args);
}

/**
 * Whether another page exists and can still be requested. `nextOffset` is the
 * raw index after the hits the source returned; it is not the shown count when
 * a source page is filtered or a duplicate was dropped. Load more stops at the
 * shared 10000-result window instead of sending a request the backend refuses.
 */
function pageHasMore(page: SearchPage, offset: number, limit: number): boolean {
  const next = page.nextOffset ?? offset + page.hits.length;
  if (next <= offset) return false;
  if (next >= DISCOVER_RESULT_LIMIT) return false;
  if (page.totalHits !== undefined) return next < page.totalHits;
  return next - offset >= limit;
}

// Single-project flows use a positive generation counter.
const QUEUE_FLOW_ID = -1;

interface InstallRequest {
  flowId: number;
  reservation: Promise<string>;
  id?: string;
  cancellation?: Promise<void>;
}

function filePin(flow: ResourceTargetFlow) {
  if (flow.pinnedVersionId === undefined) return {};
  return flow.source === "modrinth"
    ? { resourceVersionId: flow.pinnedVersionId }
    : { fileId: Number(flow.pinnedVersionId) };
}

interface DiscoverFeedback { error: LauncherError; kind: "info" | "error"; retry?: () => void }
interface DiscoverOptions {
  onNotice?: (code: string, params?: Record<string, unknown>) => void;
  onFeedback?: (feedback: DiscoverFeedback) => void;
  /** Browsing one instance's Content tab: the target is fixed and matching is locked. */
  boundInstance?: Instance;
  boundInstanceId?: string;
  /** The instances a CurseForge project can go to while its file is not chosen yet. */
  instances?: readonly FittableInstance[];
}

/** Every instance as a place a project can go, by what the project says it supports. */
function chooseableTargets(project: ResourceProject, instances: readonly FittableInstance[]): TargetRow[] {
  return instances.map((instance): TargetRow => {
    const versionId = instance.versionId ?? "";
    const fit = projectTargetFit(project, instance.gameVersion, instance.loader);
    return {
      kind: "instance", instanceId: instance.id, versionId, name: instance.name,
      gameVersion: instance.gameVersion ?? versionId, loader: instance.loader ?? null,
      compatible: fit.state === "fits" || fit.state === "unknown",
      reason: fit.state === "needsVersion" ? "gameVersionMismatch" : fit.state === "needsLoader" ? "loaderMismatch" : null,
    };
  });
}

export type DiscoverLoaderFilter = ReturnType<typeof modLoader>;

export function useDiscover(callbacks: DiscoverOptions = {}) {
  const { selectedVersionId, selectedInstance, run, refresh, selectInstance, selectVersion, watchSelection } = useLauncher();
  const boundInstance = callbacks.boundInstance;
  const bound = Boolean(boundInstance);
  const targetInstance = boundInstance ?? selectedInstance;
  const targetInstanceId = targetInstance?.id;
  // A bound instance names its own version profile; otherwise the picker's version wins.
  const targetVersionId = boundInstance ? boundInstance.versionId : selectedVersionId;
  const [source, updateSource] = useState<ResourceSource>("modrinth");
  const [favorites, setFavorites] = useState<Record<string, ResourceProject[]>>({});
  const [favoritesOnly, setFavoritesOnly] = useState(false);
  const [resourceType, updateResourceType] = useState<DiscoverType>("mod");
  const [query, setQuery] = useState("");
  const [search, updateSearch] = useState("");
  const [retryNonce, setRetryNonce] = useState(0);
  const [rawSort, updateSort] = useState<DiscoverSort>(DEFAULT_SORT.modrinth);
  const [favoriteSort, setFavoriteSort] = useState<DiscoverSort>("downloads");
  const sorts = favoritesOnly ? FAVORITE_SORTS : DISCOVER_SORTS[source];
  const sort = favoritesOnly ? favoriteSort : rawSort;
  const [matchRequested, updateMatchInstance] = useState(Boolean(targetVersionId));
  const matchInstance = bound || (matchRequested && Boolean(targetVersionId));
  const [gameVersion, updateGameVersion] = useState("");
  const [preferredLoader, updateLoader] = useState<DiscoverLoaderFilter>("");
  // CurseForge's remote modLoaderType requires gameVersion. Keep the user's
  // choice for local favorites, other sources and the next specific version.
  const loaderNeedsVersion = source === "curseforge" && resourceType === "mod" && !favoritesOnly && !matchInstance && !gameVersion;
  const loader = loaderNeedsVersion ? "" : preferredLoader;
  const [result, setResult] = useState<DiscoverResult>({ key: "", items: [], hasMore: false });
  const [requestState, setRequestState] = useState({ key: "", pending: true, error: "" });
  const [notice, setNotice] = useState("");
  const [feedback, setFeedback] = useState<DiscoverFeedback>();
  const [loadingMore, setLoadingMore] = useState(false);
  const [loadMoreError, setLoadMoreError] = useState("");
  const [focusId, setFocusId] = useState<string>();
  const [selection, setSelection] = useState<{ key: string; project: ResourceProject }>();
  const [details, setDetails] = useState<ResourceProjectDetails>();
  const [detailsLoading, setDetailsLoading] = useState(false);
  const [detailsError, setDetailsError] = useState("");
  const [versionsHasMore, setVersionsHasMore] = useState(false);
  const [versionsLoading, setVersionsLoading] = useState(false);
  const [versionsError, setVersionsError] = useState("");
  const [modpack, setModpack] = useState<{ project: ResourceProject; source: ResourceSource }>();
  const closeModpack = useCallback(() => setModpack(undefined), []);
  const [targetFlow, setTargetFlow] = useState<ResourceTargetFlow>();
  const [resolvedContext, setResolvedContext] = useState<{ key: string; profileKey: string; value?: ResourceContext }>();
  const [installed, setInstalled] = useState<ReadonlySet<string>>(() => new Set());
  const [installingKey, setInstallingKey] = useState<string>();
  /** The project and the instance whose install just finished; the row says so for a moment. */
  const [landedKey, setLandedKey] = useState<string>();
  useEffect(() => {
    if (!landedKey) return;
    const timer = window.setTimeout(() => setLandedKey(undefined), MOTION.duration.highlight * 1000);
    return () => window.clearTimeout(timer);
  }, [landedKey]);
  const searchGeneration = useRef(0);
  const pageGeneration = useRef(0);
  const detailGeneration = useRef(0);
  const versionsGeneration = useRef(0);
  const targetGeneration = useRef(0);
  const loadingMoreRef = useRef(false);
  const versionsLoadingRef = useRef(false);
  /** The raw index after the version hits received, not the shown row count. */
  const versionsNextOffset = useRef(0);
  const activeInstall = useRef<InstallRequest>(undefined);
  /** Project-level required dependency counts, shared by the install dialog and the details request. */
  const dependencyCounts = useRef<Map<string, number>>(new Map());
  const filterKey = bound ? "bound" : matchInstance ? "match" : `${gameVersion}\u0000${loader}`;
  const revision = useInstanceProfileRevision();
  const profileKey = JSON.stringify([targetVersionId, targetInstanceId, targetInstance?.gameDirectory, targetInstance?.loader, targetInstance?.loaderVersion]);
  const selectionKey = JSON.stringify([profileKey, revision]);
  const shelf = source + ":" + resourceType;
  const saved = favorites[shelf];
  const contextKey = JSON.stringify([source, resourceType, search, sort, selectionKey, filterKey, favoritesOnly, retryNonce]);
  function favorite(project: ResourceProject) {
    if (!canUseProject(project)) return;
    setFavorites(previous => {
      const list = previous[shelf] ?? [];
      const others = list.filter(item => item.project_id !== project.project_id);
      return { ...previous, [shelf]: others.length < list.length ? others : [project, ...list] };
    });
  }
  const latestContext = useRef(contextKey);
  latestContext.current = contextKey;
  const blocked = useRef(true);
  const resources = result.source === source ? result.items : [];
  const loading = requestState.key !== contextKey || requestState.pending;
  const error = requestState.key === contextKey ? requestState.error : "";
  const context = resolvedContext?.key === selectionKey ? resolvedContext.value : undefined;
  // A retry can resolve a different profile even with the same selection id.
  // Only the accepted first page may supply labels, actions or a next offset.
  const activeFilters = matchInstance
    ? searchFilters(source, resourceType, context?.gameVersion, context?.loader)
    : searchFilters(source, resourceType, gameVersion, loader);
  const stale = loading || Boolean(error) || result.key !== contextKey
    || result.filters?.gameVersion !== activeFilters.gameVersion
    || result.filters?.loader !== activeFilters.loader
    || result.filters?.gameVersionOnly !== activeFilters.gameVersionOnly;
  const total = stale ? undefined : result.total;
  const hasMore = !stale && result.hasMore;
  const selectedProject = selection?.key === contextKey ? selection.project : undefined;
  const installedKey = useCallback((project: ResourceProject, projectSource: ResourceSource, instanceId?: string) =>
    `${instanceId ?? ""}:${projectSource}:${project.project_id}`, []);
  /** The same for one finished install, which may also have gone to a plain version folder. */
  const landingKey = useCallback((project: ResourceProject, projectSource: ResourceSource, instanceId?: string | null, versionId?: string) =>
    installedKey(project, projectSource, instanceId || `version:${versionId ?? ""}`), [installedKey]);
  function reportFeedback(value: DiscoverFeedback) { setFeedback(value); callbacks.onFeedback?.(value); }
  function reportNotice(code: string, params?: Record<string, unknown>) { setNotice(code); callbacks.onNotice?.(code, params); }
  function restartSearch() { blocked.current = true; ++targetGeneration.current; ++pageGeneration.current; }

  const setSource = useCallback((next: ResourceSource) => {
    if (next !== source) {
      restartSearch();
      updateSource(next);
      updateSort(current => DISCOVER_SORTS[next].includes(current) ? current : DEFAULT_SORT[next]);
    }
  }, [source]);
  const setSort = useCallback((next: DiscoverSort) => {
    if (next !== sort && sorts.includes(next)) {
      restartSearch();
      if (favoritesOnly) setFavoriteSort(next);
      else updateSort(next);
    }
  }, [favoritesOnly, sort, sorts]);
  const setResourceType = useCallback((next: DiscoverType) => {
    if (next !== resourceType) { restartSearch(); updateResourceType(next); }
  }, [resourceType]);
  const setSearch = useCallback((next: string) => {
    restartSearch();
    if (next !== search) updateSearch(next); else setRetryNonce(nonce => nonce + 1);
  }, [search]);
  /** Unlocks the filters and seeds them with the target's resolved values. */
  const setMatchInstance = useCallback((next: boolean) => {
    if (bound || !targetVersionId || next === matchInstance) return;
    restartSearch();
    if (!next) {
      updateGameVersion(context?.gameVersion ?? "");
      updateLoader(modLoader(context?.loader));
    }
    updateMatchInstance(next);
  }, [bound, context, matchInstance, targetVersionId]);
  const setGameVersionFilter = useCallback((next: string) => {
    if (matchInstance || next === gameVersion) return;
    restartSearch();
    updateMatchInstance(false);
    updateGameVersion(next);
  }, [gameVersion, matchInstance]);
  const setLoaderFilter = useCallback((next: DiscoverLoaderFilter) => {
    if (matchInstance || next === preferredLoader) return;
    if (!loaderNeedsVersion) restartSearch();
    updateMatchInstance(false);
    updateLoader(next);
  }, [loaderNeedsVersion, matchInstance, preferredLoader]);
  const applyModFilter = useCallback((nextVersion: string, nextLoader: DiscoverLoaderFilter,
    support?: { project: ResourceProject; rows: readonly ModSupportRow[] }) => {
    const version = nextVersion.trim();
    if (!version || bound || callbacks.boundInstanceId || resourceType !== "mod" || latestContext.current !== contextKey) return;
    restartSearch();
    updateMatchInstance(false);
    updateGameVersion(version);
    updateLoader(nextLoader);
    if (support && saved?.some(item => item.project_id === support.project.project_id)) {
      setFavorites(previous => ({
        ...previous,
        [shelf]: previous[shelf].map(item => item.project_id === support.project.project_id
          ? withModSupport(item, support.rows) : item),
      }));
    }
    // Reapplying the same pair must also close the drawer and start at page one.
    setRetryNonce(nonce => nonce + 1);
  }, [bound, callbacks.boundInstanceId, contextKey, resourceType, saved, shelf]);
  const clearFilters = useCallback(() => {
    if (bound || (!matchInstance && !gameVersion && !loader)) return;
    restartSearch();
    updateMatchInstance(false);
    updateGameVersion("");
    updateLoader("");
  }, [bound, gameVersion, loader, matchInstance]);
  const clearNotice = useCallback(() => setNotice(""), []);
  const clearFeedback = useCallback(() => setFeedback(undefined), []);
  const clearFocus = useCallback(() => setFocusId(undefined), []);
  const closeProject = useCallback(() => {
    ++detailGeneration.current;
    ++versionsGeneration.current;
    versionsLoadingRef.current = false;
    versionsNextOffset.current = 0;
    setSelection(undefined); setDetails(undefined); setDetailsError(""); setDetailsLoading(false);
    setVersionsHasMore(false); setVersionsLoading(false); setVersionsError("");
  }, []);
  const closeTarget = useCallback(() => {
    ++targetGeneration.current;
    setTargetFlow(current => current ? { ...current, open: false } : undefined);
  }, []);

  useEffect(() => {
    const request = ++searchGeneration.current;
    ++pageGeneration.current;
    ++targetGeneration.current; blocked.current = true; closeProject();
    setTargetFlow(current => current?.status === "creating" || current?.status === "installing" ? { ...current, open: false } : undefined);
    setRequestState({ key: contextKey, pending: true, error: "" });
    setNotice("");
    setLoadMoreError("");
    setFocusId(undefined);
    loadingMoreRef.current = false;
    setLoadingMore(false);
    const current = () => request === searchGeneration.current && latestContext.current === contextKey;
    void (async () => {
      let value: ResourceContext | undefined;
      if (targetVersionId) {
        try { value = await command<ResourceContext>("get_resource_context", { versionId: targetVersionId, instanceId: targetInstanceId }); }
        // A failed repeat lookup must not widen the search while the controls
        // still show the last answer for this exact profile and revision.
        catch { value = context; }
      }
      if (!current()) return;
      // A failed background lookup is not evidence of a changed loader.
      // Keep the last answer for this destination until a retry resolves it.
      setResolvedContext(previous => !value && previous?.profileKey === profileKey
        ? previous : { key: selectionKey, profileKey, value });
      if (matchInstance && resourceType !== "modpack" && !value?.gameVersion?.trim()) {
        setRequestState({ key: contextKey, pending: false, error: "profileUnavailable" });
        return;
      }
      const filters = matchInstance
        ? searchFilters(source, resourceType, value?.gameVersion, value?.loader)
        : activeFilters;
      const matchedTarget = matchInstance && targetInstanceId ? value : undefined;
      if (favoritesOnly) {
        const needle = search.toLowerCase();
        const items = (saved ?? []).filter(item => {
          if (!matchesProjectFilters(item, filters.gameVersion, filters.loader)) return false;
          return [item.title, item.author, item.slug].some(value => value?.toLowerCase().includes(needle));
        });
        items.sort(sort === "name"
          ? (a, b) => a.title.localeCompare(b.title)
          : (a, b) => b.downloads - a.downloads);
        setResult({ key: contextKey, source, items, total: items.length, hasMore: false, filters, matchedTarget });
        return;
      }
      const page = await fetchSearchPage({
        source, query: search, resourceType, sort, offset: 0, limit: SEARCH_PAGE_SIZE,
        ...filters,
      });
      if (current()) setResult({
        key: contextKey, source, items: page.hits, total: page.totalHits,
        nextOffset: page.nextOffset ?? page.hits.length,
        hasMore: pageHasMore(page, 0, SEARCH_PAGE_SIZE), filters, matchedTarget,
      });
    })().catch(cause => {
      if (current()) setRequestState({ key: contextKey, pending: false, error: normalizeError(cause).code });
    }).finally(() => {
      if (current()) { blocked.current = false; setRequestState(current => ({ ...current, pending: false })); }
    });
    return () => { ++searchGeneration.current; ++pageGeneration.current; };
  }, [bound, closeProject, contextKey, favoritesOnly, favoritesOnly ? saved : undefined, gameVersion, loader, matchInstance, profileKey, resourceType, retryNonce, search, selectionKey, sort, source, targetInstanceId, targetVersionId]);

  const loadMore = useCallback(async () => {
    if (blocked.current || loadingMoreRef.current || !hasMore || latestContext.current !== contextKey) return;
    const key = contextKey;
    const offset = result.nextOffset ?? result.items.length;
    const limit = Math.min(SEARCH_PAGE_SIZE, DISCOVER_RESULT_LIMIT - offset);
    if (limit <= 0) return;
    const request = ++pageGeneration.current;
    loadingMoreRef.current = true;
    setLoadingMore(true);
    setLoadMoreError("");
    try {
      const page = await fetchSearchPage({
        source, query: search, resourceType, sort, offset, limit,
        ...result.filters,
      });
      if (request !== pageGeneration.current || latestContext.current !== key) return;
      const nextOffset = page.nextOffset ?? offset + page.hits.length;
      const seen = new Set(result.items.map(project => project.project_id));
      const added = page.hits.filter(project => {
        if (seen.has(project.project_id)) return false;
        seen.add(project.project_id);
        return true;
      });
      setResult(current => current.key === key && current.source === source
        ? {
          ...current,
          items: [...current.items, ...added],
          total: page.totalHits ?? current.total,
          nextOffset,
          hasMore: pageHasMore(page, offset, limit),
        }
        : current);
      if (added.length) setFocusId(added[0].project_id);
    } catch (cause) {
      if (request === pageGeneration.current && latestContext.current === key) setLoadMoreError(normalizeError(cause).code);
    } finally {
      // A stale page must not clear the guard of the request that replaced it.
      if (request === pageGeneration.current) {
        loadingMoreRef.current = false;
        setLoadingMore(false);
      }
    }
  }, [contextKey, hasMore, resourceType, result, search, sort, source]);

  const canUseProject = useCallback((project: ResourceProject) => !blocked.current
    && !stale && latestContext.current === contextKey && result.items.includes(project), [contextKey, result, stale]);

  const requiredDependencyCount = useCallback(async (project: ResourceProject): Promise<number | undefined> => {
    const key = `${source}:${project.project_id}`;
    const cached = dependencyCounts.current.get(key);
    if (cached !== undefined) return cached;
    try {
      const value = await command<ResourceProjectDetails>(source === "modrinth" ? "get_modrinth_project_details" : "get_curseforge_project_details", {
        projectId: project.project_id, versionId: targetVersionId || undefined, instanceId: targetInstanceId, resourceType,
      });
      const count = value.dependencies.filter(dependency => dependency.kind === "required").length;
      dependencyCounts.current.set(key, count);
      return count;
    } catch {
      return undefined;
    }
  }, [resourceType, source, targetInstanceId, targetVersionId]);

  const loadProject = useCallback(async (project: ResourceProject) => {
    if (!canUseProject(project)) return;
    ++targetGeneration.current;
    setTargetFlow(current => current?.status === "creating" ? { ...current, open: false } : undefined);
    setSelection({ key: contextKey, project }); setDetails(undefined); setDetailsError("");
    ++versionsGeneration.current;
    versionsLoadingRef.current = false;
    versionsNextOffset.current = 0;
    setVersionsHasMore(false); setVersionsLoading(false); setVersionsError("");
    const request = ++detailGeneration.current;
    setDetailsLoading(true);
    try {
      const value = await command<ResourceProjectDetails>(source === "modrinth" ? "get_modrinth_project_details" : "get_curseforge_project_details", {
        projectId: project.project_id, versionId: targetVersionId || undefined, instanceId: targetInstanceId, resourceType,
      });
      if (request === detailGeneration.current && latestContext.current === contextKey) {
        versionsNextOffset.current = value.versions.length;
        setDetails(value);
        setVersionsHasMore(Boolean(value.hasMoreVersions));
        dependencyCounts.current.set(`${source}:${project.project_id}`, value.dependencies.filter(dependency => dependency.kind === "required").length);
      }
    } catch (cause) {
      if (request === detailGeneration.current && latestContext.current === contextKey) setDetailsError(normalizeError(cause).code);
    } finally {
      if (request === detailGeneration.current && latestContext.current === contextKey) setDetailsLoading(false);
    }
  }, [canUseProject, contextKey, resourceType, source, targetInstanceId, targetVersionId]);

  const loadMoreVersions = useCallback(async () => {
    if (!selectedProject || !details || !versionsHasMore || versionsLoadingRef.current) return;
    const request = detailGeneration.current;
    const token = ++versionsGeneration.current;
    const key = contextKey;
    const offset = versionsNextOffset.current;
    const shown = details.versions.length;
    versionsLoadingRef.current = true;
    setVersionsLoading(true);
    setVersionsError("");
    try {
      const page = await command<ResourceVersionPage>(source === "modrinth" ? "get_modrinth_project_versions" : "get_curseforge_project_versions", {
        projectId: selectedProject.project_id, versionId: targetVersionId || undefined, instanceId: targetInstanceId, resourceType, offset,
      });
      if (request !== detailGeneration.current || token !== versionsGeneration.current || latestContext.current !== key) return;
      const added = page.versions.filter(version => !details.versions.some(shown => shown.id === version.id));
      setDetails(current => {
        if (!current || current.versions.length !== shown) return current;
        const seen = new Set(current.versions.map(version => version.id));
        return {
          ...current,
          versions: [...current.versions, ...added.filter(version => {
            if (seen.has(version.id)) return false;
            seen.add(version.id);
            return true;
          })],
        };
      });
      // Count every hit the source returned, including a duplicate dropped at
      // the page boundary, so the next raw index stays aligned.
      versionsNextOffset.current = page.nextOffset ?? offset + page.versions.length;
      setVersionsHasMore(page.hasMore);
    } catch (cause) {
      if (request === detailGeneration.current && token === versionsGeneration.current && latestContext.current === key) setVersionsError(normalizeError(cause).code);
    } finally {
      // A stale request must not re-enable the button of a newer page.
      if (token === versionsGeneration.current) {
        versionsLoadingRef.current = false;
        setVersionsLoading(false);
      }
    }
  }, [contextKey, details, resourceType, selectedProject, source, targetInstanceId, targetVersionId, versionsHasMore]);

  async function resolveTargets(flow: ResourceTargetFlow, trySelected: boolean, key = contextKey) {
    const plan = await command<ResourceTargetPlan>("resolve_resource_targets", { ...{ source: flow.source, projectId: flow.project.project_id, resourceType: flow.resourceType }, ...filePin(flow) });
    if (targetGeneration.current !== flow.id || latestContext.current !== key) return;
    const next = { ...flow, plan, status: "choose" as const, open: true, error: undefined };
    const selected = bound
      ? plan.targets.find(row => row.compatible && (row.instanceId ?? undefined) === targetInstanceId)
      : plan.targets.find(row => row.compatible && row.versionId === selectedVersionId && (row.instanceId ?? undefined) === selectedInstance?.id);
    if (trySelected && selected && !plan.manualOnly) { await executeInstall(next, selected); return; }
    if (bound && !(plan.manualOnly && selected)) {
      // A bound Content tab has no target picker: say why the item cannot go there.
      reportFeedback({ error: normalizeError({ code: "resource.noCompatibleVersion" }), kind: "error" });
      setTargetFlow(undefined);
      return;
    }
    const required = await requiredDependencyCount(flow.project);
    if (targetGeneration.current !== flow.id || latestContext.current !== key) return;
    setTargetFlow({ ...next, requiredDependencies: required });
  }

  function reserveInstall(flow: Pick<ResourceTargetFlow, "id" | "source" | "project" | "resourceType">, target: ResourceTaskTarget) {
    const request: InstallRequest = {
      flowId: flow.id,
      reservation: Promise.resolve().then(() => command<string>("reserve_resource_task", {
        request: { source: flow.source, projectId: flow.project.project_id, resourceType: flow.resourceType, target },
      })),
    };
    activeInstall.current = request;
    return request;
  }

  async function reservedId(request: InstallRequest) {
    const id = await request.reservation;
    request.id = id;
    if (request.cancellation) {
      await request.cancellation;
      throw { code: "download.cancelled" };
    }
    setTargetFlow(current => current?.id === request.flowId ? { ...current, taskId: id } : current);
    return id;
  }

  async function cancelInstall(flowId: number) {
    const request = activeInstall.current;
    if (!request || request.flowId !== flowId) return;
    request.cancellation ??= request.reservation.then(async id => {
      await command("cancel_download_task", { taskId: id });
    });
    try { await request.cancellation; }
    finally { request.cancellation = undefined; }
  }

  function releaseUnclaimed(request: InstallRequest, error: LauncherError) {
    if (request.id && !request.cancellation && error.code !== "download.cancelled") {
      // Dispatch may fail before the command claims its reservation. The
      // request ID cannot name another installation of the same project.
      void command("cancel_download_task", { taskId: request.id }).catch(() => {});
    }
  }

  async function dispatchInstall(
    request: InstallRequest, source: ResourceSource, projectId: string, kind: DiscoverType,
    destination: Extract<ResourceTaskTarget, { mode: "existing" }>, current?: () => boolean,
  ) {
    const taskId = await reservedId(request);
    if (current && !current()) {
      await command("cancel_download_task", { taskId });
      throw { code: "download.cancelled" };
    }
    const { mode: _mode, ...target } = destination;
    return command<ResourceInstallResult | null>(source === "modrinth" ? "install_resource" : "install_curseforge_resource", {
      projectId, ...target, resourceType: kind, taskId,
    });
  }

  const queue = useInstallQueue({
    instance: callbacks.boundInstanceId ? boundInstance : targetInstance,
    // Keep the last resolved profile during a refresh. A different resolved
    // game version or loader invalidates the batch, a reload by itself does not.
    bound, profile: resolvedContext?.profileKey === profileKey ? resolvedContext.value : undefined, installingKey, busy: Boolean(installingKey || targetFlow?.open || modpack),
    onError: cause => reportFeedback({ error: normalizeError(cause), kind: "error" }),
    onSuccess: count => reportNotice("queueInstalled", { count }),
    cancel: () => cancelInstall(QUEUE_FLOW_ID),
    install: async (item, target, pin, current) => {
      if (activeInstall.current || !current()) throw { code: "download.cancelled" };
      const destination = { mode: "existing" as const, ...target, ...pin };
      const request = reserveInstall({ ...item, id: QUEUE_FLOW_ID }, destination);
      setInstallingKey(item.key);
      try {
        const result = await dispatchInstall(request, item.source, item.project.project_id, item.resourceType, destination, current);
        setInstalled(previous => new Set(previous).add(installedKey(item.project, item.source, target.instanceId)));
        if (!result?.alreadyInstalled) setLandedKey(landingKey(item.project, item.source, target.instanceId, target.versionId));
      } catch (cause) {
        const error = normalizeError(cause);
        releaseUnclaimed(request, error);
        throw error;
      } finally {
        if (activeInstall.current === request) activeInstall.current = undefined;
        setInstallingKey(undefined);
      }
    },
  });

  async function executeInstall(flow: ResourceTargetFlow, row: TargetRow) {
    if (activeInstall.current) return;
    const pin = filePin(flow);
    const destination = { mode: "existing" as const, versionId: row.versionId, instanceId: row.instanceId ?? undefined, ...pin };
    const request = reserveInstall(flow, destination);
    const flowContext = latestContext.current;
    const installScope = targetInstanceId ?? "";
    setInstallingKey(`${flow.source}:${flow.project.project_id}`);
    setTargetFlow(current => current?.id === flow.id ? { ...flow, taskId: undefined, open: current.open && current.status !== "resolving", status: "installing" } : current);
    await run("resource.install", async () => {
      try {
        const installedResource = await dispatchInstall(request, flow.source, flow.project.project_id, flow.resourceType, destination);
        if (row.instanceId === targetInstanceId && row.versionId === targetVersionId) {
          queue.remove(flow.source + ":" + flow.project.project_id);
        }
        // Another instance picked while this downloaded stays picked.
        if (flow.selectionKept()) {
          if (row.instanceId) selectInstance(row.instanceId); else selectVersion(row.versionId);
        }
        setInstalled(current => {
          const next = new Set(current);
          next.add(installedKey(flow.project, flow.source, installScope));
          return next;
        });
        if (!installedResource?.alreadyInstalled) setLandedKey(landingKey(flow.project, flow.source, row.instanceId, row.versionId));
        const dependencies = installedResource?.dependencyCount ?? 0;
        if (installedResource?.alreadyInstalled) {
          reportNotice("resourceAlreadyInstalled");
        } else if (dependencies > 0) {
          reportNotice("resourceInstalledWithDependencies", {
            count: dependencies,
            changed: installedResource?.changedCount ?? dependencies + 1,
          });
        } else {
          reportNotice("resourceInstalled");
        }
        setTargetFlow(current => current?.id === flow.id ? { ...current, open: false, status: "choose" } : current);
      } catch (cause) {
        const error = normalizeError(cause);
        releaseUnclaimed(request, error);
        // A file to download by hand is shown in the picker, which explains it.
        const manualFile = error.code === "resource.manualDownload" && flow.source === "curseforge"
          && typeof error.params.fileId === "string" && /^[1-9]\d*$/.test(error.params.fileId) ? error.params.fileId : undefined;
        if ((targetErrors.has(error.code) || manualFile) && latestContext.current === flowContext && targetGeneration.current === flow.id) {
          if (!manualFile && flow.source === "curseforge" && flow.pinnedVersionId === undefined) setTargetFlow({ ...flow, open: true, status: "curseforge", error });
          else {
            const next = { ...flow, id: ++targetGeneration.current, status: "resolving" as const, pinnedVersionId: flow.pinnedVersionId ?? manualFile };
            try { await resolveTargets(next, false); }
            catch (cause) {
              if (targetGeneration.current === next.id && latestContext.current === flowContext) setTargetFlow({ ...next, open: true, status: "error", error: normalizeError(cause) });
            }
          }
        } else reportFeedback({ error, kind: error.code === "download.cancelled" ? "info" : "error" });
        setTargetFlow(current => current?.id === flow.id && current.status === "installing" ? { ...current, status: "choose" } : current);
      } finally {
        setInstallingKey(undefined);
        if (activeInstall.current === request) activeInstall.current = undefined;
      }
    });
  }

  async function installProject(project: ResourceProject, pinnedVersionId?: string) {
    if (!canUseProject(project)) return;
    if (resourceType === "modpack") { setModpack({ project, source }); return; }
    if (activeInstall.current) return;
    if (source === "curseforge" && pinnedVersionId !== undefined &&
      (!/^[1-9]\d*$/.test(pinnedVersionId) || Number(pinnedVersionId) > 0xffff_ffff)) return;
    const flow: ResourceTargetFlow = {
      id: ++targetGeneration.current, selectionKept: watchSelection(), open: true,
      status: "resolving", source, resourceType, project, pinnedVersionId,
    };
    if (source === "curseforge" && pinnedVersionId === undefined) {
      if (!targetInstance) {
        // "Choose when installing" asks every time, whatever version was last
        // selected. The file that fits is found once an instance is picked.
        const targets = chooseableTargets(project, callbacks.instances ?? []);
        setTargetFlow(targets.some(target => target.compatible)
          ? { ...flow, status: "choose", plan: { projectId: project.project_id, title: project.title, projectType: project.project_type, targets, manifestUnavailable: false } }
          : { ...flow, status: "curseforge" });
        return;
      }
      await executeInstall(flow, {
        kind: "instance", instanceId: targetInstance.id, versionId: targetInstance.versionId, name: targetInstance.name,
        gameVersion: context?.gameVersion ?? "", loader: context?.loader ?? null, compatible: true,
      });
      return;
    }
    setTargetFlow(flow);
    try { await resolveTargets(flow, Boolean(targetInstance)); }
    catch (cause) { if (targetGeneration.current === flow.id && latestContext.current === contextKey) setTargetFlow({ ...flow, status: "error", error: normalizeError(cause) }); }
  }

  async function installInto(row: TargetRow) { if (targetFlow) await executeInstall(targetFlow, row); }

  async function createAndInstall(creation: ResourceCreateRequest) {
    const flow = targetFlow;
    if (!flow || activeInstall.current) return;
    const installScope = targetInstanceId ?? "";
    const target = { ...creation, ...filePin(flow) };
    const request = reserveInstall(flow, { mode: "create", ...target });
    setTargetFlow({ ...flow, taskId: undefined, status: "creating", error: undefined });
    setInstallingKey(`${flow.source}:${flow.project.project_id}`);
    await run("resource.install", async () => {
      try {
        const taskId = await reservedId(request);
        const value = await command<ResourceInstanceResult>("create_instance_for_resource", { source: flow.source, projectId: flow.project.project_id, resourceType: flow.resourceType, ...target, taskId });
        // The instance exists from here on: a failed read of the launcher's data
        // must not offer to create it again.
        await refresh();
        if (flow.selectionKept()) { selectVersion(value.instance.versionId); selectInstance(value.instance.id); }
        setInstalled(current => {
          const next = new Set(current);
          next.add(installedKey(flow.project, flow.source, installScope));
          return next;
        });
        setLandedKey(installedKey(flow.project, flow.source, value.instance.id));
        const dependencies = value.install?.dependencyCount ?? 0;
        if (dependencies > 0) {
          reportNotice("resourceInstalledNewWithDependencies", {
            count: dependencies,
            changed: value.install?.changedCount ?? dependencies + 1,
          });
        } else {
          reportNotice("resourceInstalledNew");
        }
        setTargetFlow(current => current?.id === flow.id ? { ...current, open: false, status: "choose" } : current);
      } catch (cause) {
        const error = normalizeError(cause);
        releaseUnclaimed(request, error);
        if (error.code === "resource.installAfterCreate" && typeof error.params.instanceId === "string") {
          await refresh();
          if (flow.selectionKept()) {
            if (typeof error.params.versionId === "string") selectVersion(error.params.versionId);
            selectInstance(error.params.instanceId);
          }
          const row: TargetRow = { kind: "instance", instanceId: error.params.instanceId, versionId: typeof error.params.versionId === "string" ? error.params.versionId : "", name: String(error.params.instanceName ?? creation.name), gameVersion: creation.gameVersion, loader: creation.loader, compatible: true };
          reportFeedback({ error, kind: "error", retry: () => {
            void (async () => {
              let target = row;
              if (!target.versionId) {
                const plan = await command<ResourceTargetPlan>("resolve_resource_targets", { ...{ source: flow.source, projectId: flow.project.project_id, resourceType: flow.resourceType }, ...filePin(flow) });
                const retained = plan.targets.find(candidate => candidate.instanceId === row.instanceId && candidate.compatible);
                if (!retained) throw normalizeError({ code: "resource.versionMissing" });
                target = retained;
                selectVersion(target.versionId); selectInstance(target.instanceId ?? undefined);
              }
              await executeInstall(flow, target);
            })().catch(cause => reportFeedback({ error: normalizeError(cause), kind: "error" }));
          } });
          setTargetFlow(current => current?.id === flow.id ? { ...current, open: false, status: "choose" } : current);
        } else {
          reportFeedback({ error, kind: error.code === "download.cancelled" ? "info" : "error" });
          setTargetFlow(current => current?.id === flow.id ? { ...current, status: "choose" } : current);
        }
      } finally {
        setInstallingKey(undefined);
        if (activeInstall.current === request) activeInstall.current = undefined;
      }
    });
  }

  const installedNow = useCallback((project: ResourceProject) =>
    installed.has(installedKey(project, source, targetInstanceId)), [installed, installedKey, source, targetInstanceId]);
  const landedNow = useCallback((project: ResourceProject) =>
    landedKey === landingKey(project, source, targetInstanceId, targetVersionId), [landedKey, landingKey, source, targetInstanceId, targetVersionId]);

  /** The creation dialog closed when the install went to the background, and it
   *  has read the launcher's data and settled the selection by now. */
  function completed() { reportNotice("instanceInstalled"); }

  return { queue, canUseProject, saved, favorite, favoritesOnly, setFavoritesOnly, source, setSource, resourceType, setResourceType, query, setQuery, search, setSearch,
    sorts, sort, setSort, matchInstance, setMatchInstance, gameVersion, setGameVersion: setGameVersionFilter,
    loader, loaderNeedsVersion, setLoader: setLoaderFilter, applyModFilter, clearFilters,
    resources, loading, loadingMore, loadMore, loadMoreError, hasMore, total, focusId, clearFocus,
    stale, resultKey: result.key, error, notice, feedback, clearFeedback, context,
    filters: stale ? undefined : result.filters, matchedTarget: stale ? undefined : result.matchedTarget,
    selectedProject, details, detailsLoading, detailsError, versionsHasMore, versionsLoading, versionsError, loadMoreVersions,
    modpack, closeModpack, targetFlow, closeTarget, installInto, createAndInstall, cancelInstall,
    loadProject, closeProject, installProject, installed: completed, clearNotice,
    installingKey, isLanded: landedNow, isInstalled: installedNow };
}
