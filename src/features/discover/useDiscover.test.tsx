// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { command, type Instance, type ResourceProject } from "../../lib/launcher";
import { recheckInstanceGameVersions } from "../../lib/useInstanceGameVersion";
import { queueItem } from "./installQueue";
import { useDiscover } from "./useDiscover";
import type { ResourceProjectDetails, ResourceVersion, ResourceVersionPage } from "./types";

import { LeaveGuardProvider } from "../../app/leaveGuard";

const native = vi.hoisted(() => ({
  listeners: new Map<string, (event?: unknown) => void>(),
  emitTo: vi.fn(async (..._args: unknown[]) => {}),
  confirm: vi.fn(),
}));
vi.mock("../../lib/window", async (original) => ({
  ...await original<typeof import("../../lib/window")>(),
  getLauncherWindow: () => ({
    label: "main", emitTo: native.emitTo,
    listen: async (name: string, handler: () => void) => {
      native.listeners.set(name, handler);
      return () => native.listeners.delete(name);
    },
  }),
}));
vi.mock("../../components/ui/ConfirmDialog", () => ({ useConfirm: () => native.confirm }));

vi.mock("../../lib/launcher", () => ({ command: vi.fn() }));
vi.mock("../../app/controller/LauncherProvider", () => ({ useLauncher: () => ({
  selectedVersionId: "1.21.1", selectedInstance: { id: "fixture", loader: "fabric" },
  run: async (_name: string, action: () => Promise<void>) => action(), reload: async () => {}, refresh: async () => true, watchSelection: () => () => true, selectInstance: () => {}, selectVersion: () => {},
}) }));
const project: ResourceProject = { project_id: "old-mod", slug: "old-mod", title: "Old mod", description: "", author: "", downloads: 0, icon_url: null, project_type: "mod", versions: [] };
const second: ResourceProject = { ...project, project_id: "second-mod", title: "Second mod" };
const fresh: ResourceProject = { ...project, project_id: "fresh-mod", title: "Fresh mod" };
const more: ResourceProject = { ...project, project_id: "more-mod", title: "More mod" };
let current: ReturnType<typeof useDiscover>;
let options: Parameters<typeof useDiscover>[0];
let root: Root;
let container: HTMLDivElement;
const searchMock = vi.fn<(name: string, args: Record<string, unknown>) => Promise<Page>>();
const detailsMock = vi.fn<(args: Record<string, unknown> | undefined) => Promise<ResourceProjectDetails>>();
const versionsMock = vi.fn<(args: Record<string, unknown> | undefined) => Promise<ResourceVersionPage>>();

interface Page { hits: ResourceProject[]; totalHits?: number; nextOffset?: number }
function page(hits: ResourceProject[], totalHits?: number, nextOffset?: number): Page { return { hits, totalHits, nextOffset }; }
function version(id: string): ResourceVersion {
  return { id, name: id, versionNumber: id, datePublished: "2026-01-01", gameVersions: ["1.21.1"], loaders: ["fabric"], compatible: true };
}
function projectDetails(project: ResourceProject, versions: ResourceVersion[], hasMoreVersions = false): ResourceProjectDetails {
  return { project, versions, dependencies: [], hasMoreVersions };
}
function Harness() { current = useDiscover(options); return null; }
function deferredPage() {
  let resolve!: (value: Page) => void;
  let reject!: (cause: unknown) => void;
  const promise = new Promise<Page>((resolvePromise, rejectPromise) => { resolve = resolvePromise; reject = rejectPromise; });
  return { promise, resolve, reject };
}
function deferredVersions() {
  let resolve!: (value: ResourceVersionPage) => void;
  let reject!: (cause: unknown) => void;
  const promise = new Promise<ResourceVersionPage>((resolvePromise, rejectPromise) => { resolve = resolvePromise; reject = rejectPromise; });
  return { promise, resolve, reject };
}
async function flush() {
  await act(async () => { await Promise.resolve(); await Promise.resolve(); });
}
async function render(guard = false) {
  await act(async () => root.render(guard ? <LeaveGuardProvider><Harness /></LeaveGuardProvider> : <Harness />));
  await flush();
}
function lastSearch() {
  return searchMock.mock.calls.at(-1);
}

beforeEach(() => {
  options = {};
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  searchMock.mockReset().mockResolvedValue(page([project], 1));
  detailsMock.mockReset().mockResolvedValue(projectDetails(project, [version("v1")]));
  versionsMock.mockReset().mockResolvedValue({ versions: [], hasMore: false });
  vi.mocked(command).mockReset().mockImplementation(async (name, args) => {
    if (name === "get_resource_context") return { gameVersion: "1.21.1", loader: "fabric" };
    if (name === "search_modrinth" || name === "search_curseforge") {
      return searchMock(name, (args ?? {}) as Record<string, unknown>);
    }
    if (name === "get_modrinth_project_details" || name === "get_curseforge_project_details") {
      return detailsMock((args ?? {}) as Record<string, unknown>);
    }
    if (name === "get_modrinth_project_versions" || name === "get_curseforge_project_versions") {
      return versionsMock((args ?? {}) as Record<string, unknown>);
    }
    return null;
  });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
});
afterEach(() => { act(() => root.unmount()); container.remove(); });

async function startAuroraQueue(guard = false) {
  options = { boundInstance: { id: "Aurora", versionId: "1.21.1", loader: "fabric" } as Instance };
  const normal = vi.mocked(command).getMockImplementation()!;
  let release!: () => void;
  const wait = new Promise<void>(resolve => { release = resolve; });
  vi.mocked(command).mockImplementation(async (name, args) => {
    if (name === "resolve_resource_targets") return {
      projectId: args?.projectId, projectType: "mod",
      targets: [{ kind: "instance", instanceId: "Aurora", versionId: "1.21.1", compatible: true, resourceVersionId: "v1" }],
    };
    if (name === "install_resource" && args?.projectId === project.project_id) await wait;
    return normal(name, args);
  });
  await render(guard);
  await act(async () => {
    for (const item of [project, second]) current.queue.toggle(queueItem(item, "modrinth", "mod")!);
  });
  await act(async () => current.queue.check());
  await act(async () => { void current.queue.confirm(); });
  await act(async () => current.queue.close());
  expect(current.queue.minimized).toBe(true);
  return release;
}

it.each([true, false])("blocks unrestricted Aurora searches after a profile revision fails (bound %s)", async bound => {
  if (bound) options = { boundInstance: { id: "Aurora", versionId: "1.21.1" } as Instance };
  searchMock.mockResolvedValue(page([project], 40, 20));
  await render();
  searchMock.mockClear();
  vi.mocked(command).mockRejectedValueOnce(new Error("Aurora unavailable"));
  await act(async () => recheckInstanceGameVersions());
  expect(searchMock).not.toHaveBeenCalled();
  expect(current.error).toBeTruthy();
  expect(current.stale).toBe(true);
  expect(current.canUseProject(project)).toBe(false);
  expect(current.hasMore).toBe(false);
  await act(async () => current.setSearch(""));
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ gameVersion: "1.21.1", loader: "fabric" })]);
  expect(current.error).toBe("");
  expect(current.canUseProject(project)).toBe(true);
});

it("rejects stale Aurora actions and pagination after a failed retry resolves new filters", async () => {
  searchMock.mockResolvedValueOnce(page([project], 40, 20));
  await render();
  const before = current;
  const retry = deferredPage();
  searchMock.mockImplementationOnce(() => retry.promise);
  vi.mocked(command).mockResolvedValueOnce({ gameVersion: "26.4.1", loader: "forge" });
  await act(async () => current.setSearch(""));
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ gameVersion: "26.4.1", loader: "forge" })]);
  expect(current.matchedTarget).toBeUndefined();
  await act(async () => retry.reject(new Error("Aurora offline")));
  expect(current.context?.loader).toBe("forge");
  expect(current.resources).toEqual([project]);
  expect(current.stale).toBe(true);
  expect(current.filters).toBeUndefined();
  expect(current.total).toBeUndefined();
  expect(current.hasMore).toBe(false);
  for (const view of [current, before]) {
    expect(view.canUseProject(project)).toBe(false);
    await act(async () => view.loadMore());
  }
  expect(searchMock).toHaveBeenCalledTimes(2);
  vi.mocked(command).mockResolvedValueOnce({ gameVersion: "26.4.1", loader: "forge" });
  searchMock.mockResolvedValueOnce(page([fresh], 40, 20));
  await act(async () => current.setSearch(""));
  expect(current.canUseProject(fresh)).toBe(true);
  await act(async () => current.loadMore());
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ gameVersion: "26.4.1", loader: "forge", offset: 20 })]);
});

it("keeps Aurora's matched search on its displayed filters if a repeat profile read fails", async () => {
  await render();
  vi.mocked(command).mockRejectedValueOnce(new Error("Aurora unavailable"));
  await act(async () => current.setSort("updated"));
  expect(current.context).toEqual({ gameVersion: "1.21.1", loader: "fabric" });
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({
    gameVersion: "1.21.1", loader: "fabric", sort: "updated",
  })]);
});

it.each([
  ["modrinth", ["relevance", "downloads", "follows", "newest", "updated"]],
  ["curseforge", ["downloads", "updated", "featured", "popularity", "name"]],
] as const)("pages Aurora searches on %s with the same type, sort and effective filters", async (source, sorts) => {
  searchMock.mockImplementation(async (_, args) => args.offset === 0 ? page([project], 40, 20) : page([more], 40, 40));
  await render();
  await act(async () => {
    current.setSource(source);
    current.setSearch("Aurora");
    current.setMatchInstance(false);
  });
  for (const type of ["mod", "resourcepack", "shader", "modpack"] as const) {
    for (const sort of sorts) {
      await act(async () => {
        current.setResourceType(type);
        current.setSort(sort);
        current.setGameVersion("26.4.1");
        current.setLoader("forge");
      });
      const expected = {
        query: "Aurora", resourceType: type, sort, limit: 20,
        gameVersion: type === "modpack" ? undefined : "26.4.1",
        loader: type === "mod" ? "forge" : undefined,
      };
      expect(lastSearch()).toEqual(["search_" + source, { ...expected, offset: 0 }]);
      await act(async () => current.loadMore());
      expect(lastSearch()).toEqual(["search_" + source, { ...expected, offset: 20 }]);
      expect(current.resources).toEqual([project, more]);
    }
  }
});

it.each(["modrinth", "curseforge"] as const)("filters Aurora session favorites by version and loader on %s", async source => {
  const fabric = { ...project, versions: ["1.21.1"], categories: ["fabric"] };
  const forge = { ...second, versions: ["1.21.1"], loaders: ["forge"] };
  const older = { ...fresh, versions: ["1.20.4"], loaders: ["forge"] };
  searchMock.mockResolvedValue(page([fabric, forge, older]));
  await render();
  await act(async () => { current.setSource(source); current.clearFilters(); });
  await act(async () => { for (const item of current.resources) current.favorite(item); });
  searchMock.mockClear();
  await act(async () => current.setFavoritesOnly(true));
  expect(current.total).toBe(3);
  await act(async () => current.setGameVersion("1.21.1"));
  expect(current.total).toBe(2);
  await act(async () => current.setLoader("forge"));
  expect(current.resources).toEqual([forge]);
  await act(async () => current.setMatchInstance(true));
  expect(current.resources).toEqual([fabric]);
  await act(async () => current.clearFilters());
  expect(current.total).toBe(3);
  expect(searchMock).not.toHaveBeenCalled();
});

it("retains an Aurora favorite with no loader declarations under unchanged filters", async () => {
  const unknown = { ...project, versions: ["1.21.1"] };
  searchMock.mockResolvedValue(page([unknown]));
  await render();
  await act(async () => current.favorite(unknown));
  await act(async () => current.setFavoritesOnly(true));
  expect(current.resources).toEqual([unknown]);
  await act(async () => current.setMatchInstance(false));
  await act(async () => current.setGameVersion(""));
  expect(current.resources).toEqual([unknown]);
});

it("sorts Aurora favorites locally and restores the source sort on return", async () => {
  const alpha = { ...project, title: "Aurora A", downloads: 10 };
  const beta = { ...second, title: "Aurora B", downloads: 50 };
  searchMock.mockResolvedValue(page([alpha, beta]));
  await render();
  await act(async () => { current.clearFilters(); current.setSort("newest"); });
  await act(async () => { current.favorite(beta); current.favorite(alpha); });
  await act(async () => current.setFavoritesOnly(true));
  expect(current.sort).toBe("downloads");
  expect(current.resources).toEqual([beta, alpha]);
  await act(async () => current.setSort("name"));
  expect(current.resources).toEqual([alpha, beta]);
  await act(async () => current.setFavoritesOnly(false));
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ sort: "newest" })]);
});

it("keeps the Aurora batch after an unrelated profile refresh", async () => {
  const release = await startAuroraQueue();
  await act(async () => recheckInstanceGameVersions());
  await act(async () => release());
  expect(vi.mocked(command).mock.calls.filter(([name]) => name === "install_resource")).toHaveLength(2);
});

it("retains Aurora pins through a failed background profile lookup", async () => {
  const release = await startAuroraQueue();
  vi.mocked(command).mockRejectedValueOnce(new Error("Aurora unavailable"));
  await act(async () => recheckInstanceGameVersions());
  await act(async () => release());
  expect(vi.mocked(command).mock.calls.filter(([name]) => name === "install_resource")).toHaveLength(2);
});

it("stops the Aurora batch when the resolved loader changes", async () => {
  const release = await startAuroraQueue();
  vi.mocked(command).mockResolvedValueOnce({ gameVersion: "1.21.1", loader: null });
  await act(async () => recheckInstanceGameVersions());
  await act(async () => release());
  expect(vi.mocked(command).mock.calls.filter(([name]) => name === "install_resource")).toHaveLength(1);
});

it("asks before native close stops a minimized Aurora batch", async () => {
  native.confirm.mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  const release = await startAuroraQueue(true);
  await act(async () => { native.listeners.get("launcher://close-guard-ack")!({ payload: false }); });
  const request = native.listeners.get("launcher://close-requested")!;
  await act(async () => { request(); });
  expect(native.confirm).toHaveBeenCalledOnce();
  expect(native.emitTo).not.toHaveBeenCalledWith("main", "launcher://close-approved");
  await act(async () => { request(); });
  expect(native.emitTo).toHaveBeenCalledWith("main", "launcher://close-approved");
  await act(async () => release());
  expect(vi.mocked(command).mock.calls.filter(([name]) => name === "install_resource")).toHaveLength(1);
});

it("requires explicit approval to leave a minimized Aurora batch", async () => {
  const release = await startAuroraQueue();
  const confirm = vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  expect(await current.queue.requestLeave(confirm)).toBe(false);
  expect(await current.queue.requestLeave(confirm)).toBe(true);
  await act(async () => release());
  expect(vi.mocked(command).mock.calls.filter(([name]) => name === "install_resource")).toHaveLength(1);
});

it("searches the first page with the active sort and bounded page size", async () => {
  await render();
  expect(current.resources).toEqual([project]);
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({
    query: "", resourceType: "mod", gameVersion: "1.21.1", loader: "fabric",
    offset: 0, limit: 20, sort: "relevance",
  })]);
});

it("appends the next page, updates the total, and hides load more at the end", async () => {
  searchMock.mockResolvedValueOnce(page([project, second], 4)).mockResolvedValueOnce(page([fresh, more], 4));
  await render();
  expect(current.resources).toEqual([project, second]);
  expect(current.total).toBe(4);
  expect(current.hasMore).toBe(true);

  await act(async () => { await current.loadMore(); });

  expect(current.resources).toEqual([project, second, fresh, more]);
  expect(current.total).toBe(4);
  expect(current.hasMore).toBe(false);
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ offset: 2, limit: 20, sort: "relevance" })]);
});

it("uses the next card as the focus target after appending", async () => {
  searchMock.mockResolvedValueOnce(page([project], 2)).mockResolvedValueOnce(page([fresh], 2));
  await render();
  expect(current.focusId).toBeUndefined();
  await act(async () => { await current.loadMore(); });
  expect(current.focusId).toBe("fresh-mod");
});

it.each(["query", "sort", "source"] as const)("resets paging when the %s changes", async (change) => {
  searchMock.mockResolvedValueOnce(page([project, second], 8)).mockResolvedValueOnce(page([fresh], 1));
  await render();
  expect(current.hasMore).toBe(true);
  if (change === "query") {
    await act(async () => current.setSearch("new"));
  } else if (change === "sort") {
    await act(async () => current.setSort("downloads"));
  } else {
    await act(async () => current.setSource("curseforge"));
  }
  await flush();
  expect(current.resources).toEqual([fresh]);
  expect(current.hasMore).toBe(false);
  expect(lastSearch()).toEqual([
    change === "source" ? "search_curseforge" : "search_modrinth",
    expect.objectContaining({
      offset: 0,
      sort: change === "sort" ? "downloads" : change === "source" ? "downloads" : "relevance",
    }),
  ]);
});

it.each(["query", "sort", "source"] as const)("drops a page that resolves after the %s changed", async (change) => {
  searchMock.mockResolvedValueOnce(page([project, second], 8));
  const late = deferredPage();
  searchMock.mockImplementationOnce(() => late.promise);
  await render();
  expect(current.hasMore).toBe(true);
  let pending!: Promise<void>;
  act(() => { pending = current.loadMore(); });

  searchMock.mockResolvedValue(page([fresh], 1));
  if (change === "query") {
    await act(async () => current.setSearch("new"));
  } else if (change === "sort") {
    await act(async () => current.setSort("downloads"));
  } else {
    await act(async () => current.setSource("curseforge"));
  }
  await flush();

  await act(async () => { late.resolve(page([more], 8)); await pending; });
  expect(current.resources).toEqual([fresh]);
});

it("refuses a second page while one is already loading", async () => {
  searchMock.mockResolvedValueOnce(page([project], 3));
  const first = deferredPage();
  searchMock.mockImplementationOnce(() => first.promise);
  await render();
  let firstLoad!: Promise<void>;
  act(() => { firstLoad = current.loadMore(); });
  await act(async () => { await current.loadMore(); });
  expect(searchMock).toHaveBeenCalledTimes(2);
  await act(async () => { first.resolve(page([second], 3)); await firstLoad; });
  expect(current.resources).toEqual([project, second]);
});

it("reports a failed page without dropping the current results", async () => {
  searchMock.mockResolvedValueOnce(page([project], 2));
  const failing = deferredPage();
  searchMock.mockImplementationOnce(() => failing.promise);
  await render();
  let pending!: Promise<void>;
  act(() => { pending = current.loadMore(); });
  await act(async () => { failing.reject({ code: "discover.modrinthUnreachable" }); await pending; });
  expect(current.resources).toEqual([project]);
  expect(current.loadMoreError).toBe("discover.modrinthUnreachable");
  expect(current.hasMore).toBe(true);
});

it("rejects a stale card action in the same event that changes the resource type", async () => {
  await render();
  expect(current.resources).toEqual([project]);
  const previous = current;
  await act(async () => {
    previous.setResourceType("resourcepack");
    await previous.installProject(project);
  });
  expect(command).not.toHaveBeenCalledWith("install_resource", expect.anything());
});

it("rejects a card action in the same event that retries its search", async () => {
  await render();
  expect(current.resources).toEqual([project]);
  const previous = current;
  await act(async () => {
    previous.setSearch("");
    await previous.installProject(project);
  });
  expect(command).not.toHaveBeenCalledWith("install_resource", expect.anything());
});

it("does not cancel an in-flight search when closing a project drawer", async () => {
  const pending = deferredPage();
  searchMock.mockImplementation(() => pending.promise);
  await act(async () => root.render(<Harness />));
  act(() => current.closeProject());
  await act(async () => pending.resolve(page([project])));
  expect(current.resources).toEqual([project]);
  expect(current.loading).toBe(false);
});

it("ignores an older search response after a more recent query succeeds", async () => {
  const pending = new Map<string, (value: Page) => void>();
  searchMock.mockImplementation((_name, args) => new Promise((resolve) => { pending.set(String(args.query), resolve); }));
  await act(async () => root.render(<Harness />));
  await act(async () => current.setSearch("a"));
  await act(async () => current.setSearch("ab"));
  const latest = { ...project, project_id: "latest", title: "Latest" };
  await act(async () => pending.get("ab")!({ hits: [latest] }));
  await act(async () => pending.get("a")!({ hits: [project] }));
  expect(current.resources).toEqual([latest]);
});

it.each(["success", "failure"] as const)("ignores a superseded same-query %s after the retry succeeds", async (outcome) => {
  let first!: ReturnType<typeof deferredPage>;
  let retry!: ReturnType<typeof deferredPage>;
  searchMock.mockImplementationOnce(() => (first = deferredPage()).promise)
    .mockImplementationOnce(() => (retry = deferredPage()).promise);
  await act(async () => root.render(<Harness />));
  await act(async () => current.setSearch(""));
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ query: "", offset: 0 })]);
  const latest = { ...project, project_id: "retry-result", title: "Retry result" };
  await act(async () => retry.resolve(page([latest])));
  await act(async () => {
    if (outcome === "success") first.resolve(page([project]));
    else first.reject(new Error("superseded request failed"));
  });
  expect(current.resources).toEqual([latest]);
  expect(current.loading).toBe(false);
  expect(current.stale).toBe(false);
  expect(current.error).toBe("");
});

it("keeps the retry pending when a superseded same-query request fails", async () => {
  const first = deferredPage();
  const retry = deferredPage();
  searchMock.mockImplementationOnce(() => first.promise).mockImplementationOnce(() => retry.promise);
  await act(async () => root.render(<Harness />));
  await act(async () => current.setSearch(""));
  await act(async () => first.reject(new Error("superseded request failed")));
  expect(current.loading).toBe(true);
  expect(current.error).toBe("");
  await act(async () => retry.resolve(page([project])));
  expect(current.resources).toEqual([project]);
  expect(current.loading).toBe(false);
});

it("uses the raw source offset and drops projects that are already shown", async () => {
  searchMock.mockResolvedValueOnce(page([project, second], 8, 3))
    .mockResolvedValueOnce(page([second, fresh], 8, 5))
    .mockResolvedValueOnce(page([], 8, 5));
  await render();
  expect(current.hasMore).toBe(true);

  await act(async () => { await current.loadMore(); });
  expect(current.resources.map(item => item.project_id)).toEqual(["old-mod", "second-mod", "fresh-mod"]);
  expect(current.focusId).toBe("fresh-mod");
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ offset: 3, limit: 20 })]);

  await act(async () => { await current.loadMore(); });
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ offset: 5, limit: 20 })]);
});

it("stops at the 10000 result window and requests only the remaining rows", async () => {
  searchMock.mockResolvedValueOnce(page([project], 20_000, 9_984))
    .mockResolvedValueOnce(page([fresh], 20_000, 10_000));
  await render();
  expect(current.hasMore).toBe(true);

  await act(async () => { await current.loadMore(); });
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ offset: 9_984, limit: 16 })]);
  expect(current.resources).toEqual([project, fresh]);
  expect(current.hasMore).toBe(false);
});

it("does not let a stale page clear the loading guard of a newer one", async () => {
  searchMock.mockResolvedValueOnce(page([project], 8, 1));
  const stale = deferredPage();
  searchMock.mockImplementationOnce(() => stale.promise);
  await render();
  let staleLoad!: Promise<void>;
  act(() => { staleLoad = current.loadMore(); });

  searchMock.mockResolvedValueOnce(page([second], 8, 1));
  await act(async () => current.setSearch("new"));
  await flush();
  const newer = deferredPage();
  searchMock.mockImplementationOnce(() => newer.promise);
  let newerLoad!: Promise<void>;
  act(() => { newerLoad = current.loadMore(); });

  await act(async () => { stale.resolve(page([more], 8, 2)); await staleLoad; });
  expect(current.loadingMore).toBe(true);
  await act(async () => { newer.resolve(page([more], 8, 2)); await newerLoad; });
  expect(current.resources.map(item => item.project_id)).toEqual(["second-mod", "more-mod"]);
  expect(current.loadingMore).toBe(false);
});

it("versions page uses the raw offset and drops rows that are already shown", async () => {
  searchMock.mockResolvedValueOnce(page([project], 1, 1));
  detailsMock.mockResolvedValueOnce(projectDetails(project, [version("v1")], true));
  versionsMock.mockResolvedValueOnce({ versions: [version("v1"), version("v2")], hasMore: true })
    .mockResolvedValueOnce({ versions: [version("v3")], hasMore: false });
  await render();
  await act(async () => { await current.loadProject(project); });
  await flush();
  expect(current.details?.versions.map(item => item.id)).toEqual(["v1"]);

  await act(async () => { await current.loadMoreVersions(); });
  expect(current.details?.versions.map(item => item.id)).toEqual(["v1", "v2"]);
  await act(async () => { await current.loadMoreVersions(); });
  expect(versionsMock.mock.calls.at(-1)?.[0]).toEqual(expect.objectContaining({ offset: 3 }));
  expect(current.details?.versions.map(item => item.id)).toEqual(["v1", "v2", "v3"]);
});

it("does not let a stale version page clear the loading guard of a newer one", async () => {
  searchMock.mockResolvedValueOnce(page([project, second], 2, 2));
  detailsMock.mockImplementation(async args => args?.projectId === project.project_id
    ? projectDetails(project, [version("a1")], true)
    : projectDetails(second, [version("b1")], true));
  const stale = deferredVersions();
  versionsMock.mockImplementationOnce(() => stale.promise);
  await render();
  await act(async () => { await current.loadProject(project); });
  await flush();
  let staleLoad!: Promise<void>;
  act(() => { staleLoad = current.loadMoreVersions(); });

  await act(async () => current.closeProject());
  await act(async () => { await current.loadProject(second); });
  await flush();
  expect(current.details?.versions.map(item => item.id)).toEqual(["b1"]);
  const newer = deferredVersions();
  versionsMock.mockImplementationOnce(() => newer.promise);
  let newerLoad!: Promise<void>;
  act(() => { newerLoad = current.loadMoreVersions(); });

  await act(async () => { stale.resolve({ versions: [version("a2")], hasMore: true }); await staleLoad; });
  expect(current.versionsLoading).toBe(true);
  await act(async () => { await current.loadMoreVersions(); });
  expect(versionsMock).toHaveBeenCalledTimes(2);
  await act(async () => { newer.resolve({ versions: [version("b2")], hasMore: false }); await newerLoad; });
  expect(current.details?.versions.map(item => item.id)).toEqual(["b1", "b2"]);
  expect(current.versionsLoading).toBe(false);
});

it("keeps a sort shared by both sources when the source changes", async () => {
  await render();
  await act(async () => current.setSort("downloads"));
  await flush();
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ sort: "downloads" })]);
  await act(async () => current.setSource("curseforge"));
  await flush();
  expect(lastSearch()).toEqual(["search_curseforge", expect.objectContaining({ sort: "downloads" })]);
  await act(async () => current.setSource("modrinth"));
  await flush();
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ sort: "downloads" })]);
});

it("falls back to the source default when the current sort is unsupported", async () => {
  await render();
  await act(async () => current.setSort("follows"));
  await flush();
  await act(async () => current.setSource("curseforge"));
  await flush();
  expect(lastSearch()).toEqual(["search_curseforge", expect.objectContaining({ sort: "downloads" })]);
});

it("does not filter modpacks by the target instance's game version", async () => {
  await render();
  await act(async () => current.setResourceType("modpack"));
  await flush();
  const [, args] = lastSearch()!;
  expect(args).toEqual(expect.objectContaining({ resourceType: "modpack", gameVersion: undefined, loader: undefined }));
});

it("unlocks the game version and loader filters and applies each to a fresh first page", async () => {
  await render();
  await act(async () => current.setMatchInstance(false));
  await flush();
  expect(current.gameVersion).toBe("1.21.1");
  expect(current.loader).toBe("fabric");
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ gameVersion: "1.21.1", loader: "fabric", offset: 0 })]);
  await act(async () => current.setGameVersion("1.20.1"));
  await flush();
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ gameVersion: "1.20.1", loader: "fabric", offset: 0 })]);
  await act(async () => current.setLoader("forge"));
  await flush();
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ gameVersion: "1.20.1", loader: "forge", offset: 0 })]);
  await act(async () => current.clearFilters());
  await flush();
  expect(current.matchInstance).toBe(false);
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ gameVersion: undefined, loader: undefined, offset: 0 })]);
});

it.each(["modrinth", "curseforge"] as const)("applies a supported mod pair in one %s search without changing the destination", async source => {
  await render();
  await act(async () => {
    current.setSource(source);
    current.setQuery(" Aurora ");
    current.setSearch("Aurora");
    current.setSort("updated");
  });
  const entry = queueItem(project, source, "mod")!;
  await act(async () => { current.favorite(project); current.queue.toggle(entry); });
  expect(current.matchInstance).toBe(true);
  searchMock.mockClear();
  vi.mocked(command).mockClear();

  await act(async () => current.applyModFilter(" 1.20.4 ", "forge"));

  expect(searchMock.mock.calls).toEqual([["search_" + source, {
    query: "Aurora", resourceType: "mod", sort: "updated", offset: 0, limit: 20,
    gameVersion: "1.20.4", loader: "forge",
  }]]);
  expect(current).toMatchObject({
    query: " Aurora ", search: "Aurora", source, matchInstance: false, gameVersion: "1.20.4",
    loader: "forge", loaderNeedsVersion: false, saved: [project],
    context: { gameVersion: "1.21.1", loader: "fabric" },
  });
  expect(current.matchedTarget).toBeUndefined();
  expect(current.queue.instance?.id).toBe("fixture");
  expect(current.queue.items).toEqual([entry]);
  expect(vi.mocked(command).mock.calls.map(([name]) => name)).toEqual(["get_resource_context", "search_" + source]);
});

it("applies a CurseForge version and loader together even when the loader control is disabled", async () => {
  await render();
  await act(async () => { current.setSource("curseforge"); current.clearFilters(); });
  expect(current.loaderNeedsVersion).toBe(true);
  searchMock.mockClear();
  await act(async () => current.applyModFilter("1.20.4", "neoforge"));
  expect(searchMock).toHaveBeenCalledOnce();
  expect(lastSearch()).toEqual(["search_curseforge", expect.objectContaining({ gameVersion: "1.20.4", loader: "neoforge" })]);
  await act(async () => current.applyModFilter("24w14a", ""));
  expect(lastSearch()).toEqual(["search_curseforge", expect.objectContaining({ gameVersion: "24w14a", loader: undefined })]);
  expect(current.loader).toBe("");
});

it("filters saved mods locally without losing the other favorites", async () => {
  const recent = { ...project, versions: ["1.21.1"], loaders: ["fabric"] };
  const older = { ...second, versions: ["1.20.4"], loaders: ["forge"] };
  searchMock.mockResolvedValue(page([recent, older]));
  await render();
  await act(async () => { current.favorite(recent); current.favorite(older); });
  await act(async () => current.setFavoritesOnly(true));
  expect(current.resources).toEqual([recent]);
  searchMock.mockClear();
  await act(async () => current.applyModFilter("1.20.4", "forge"));
  expect(current.favoritesOnly).toBe(true);
  expect(current.resources).toEqual([older]);
  expect(current.saved).toHaveLength(2);
  expect(searchMock).not.toHaveBeenCalled();
});

it.each(["blank", "bound", "unresolved bound", "non-mod"] as const)("leaves the current view intact for %s mod filter requests", async mode => {
  if (mode === "bound") options = { boundInstance: { id: "Aurora", versionId: "1.21.1" } as Instance };
  if (mode === "unresolved bound") options = { boundInstanceId: "Aurora" };
  await render();
  if (mode === "non-mod") await act(async () => current.setResourceType("resourcepack"));
  await act(async () => current.loadProject(project));
  searchMock.mockClear();
  await act(async () => current.applyModFilter(mode === "blank" ? "  " : "1.20.4", "forge"));
  expect(current.matchInstance).toBe(true);
  expect(current.selectedProject).toBe(project);
  expect(current.canUseProject(project)).toBe(true);
  expect(searchMock).not.toHaveBeenCalled();
});

it("ignores a support action left over from browsing before an instance was bound", async () => {
  await render();
  const previous = current;
  options = { boundInstance: { id: "Aurora", versionId: "1.21.1" } as Instance };
  await render();
  searchMock.mockClear();
  await act(async () => previous.applyModFilter("1.20.4", "forge"));
  expect(current.canUseProject(project)).toBe(true);
  expect(current.gameVersion).toBe("");
  expect(current.loader).toBe("");
  expect(searchMock).not.toHaveBeenCalled();
});

it("resets paging and closes details even when reapplying the same supported mod pair", async () => {
  searchMock.mockResolvedValue(page([project], 40, 20));
  detailsMock.mockResolvedValueOnce(projectDetails(project, [version("v1")], true));
  await render();
  await act(async () => current.setMatchInstance(false));
  await act(async () => current.loadProject(project));
  const latePage = deferredPage();
  const lateVersions = deferredVersions();
  searchMock.mockImplementationOnce(() => latePage.promise).mockResolvedValueOnce(page([fresh], 1));
  versionsMock.mockImplementationOnce(() => lateVersions.promise);
  let pending!: Promise<void[]>;
  act(() => { pending = Promise.all([current.loadMore(), current.loadMoreVersions()]); });
  expect(current.loadingMore && current.versionsLoading).toBe(true);

  await act(async () => current.applyModFilter("1.21.1", "fabric"));
  expect(lastSearch()).toEqual(["search_modrinth", expect.objectContaining({ offset: 0, gameVersion: "1.21.1", loader: "fabric" })]);
  expect(current.selectedProject).toBeUndefined();
  expect(current.details).toBeUndefined();
  expect(current.loadingMore || current.versionsLoading).toBe(false);
  await act(async () => {
    latePage.resolve(page([more], 40, 40));
    lateVersions.reject({ code: "discover.modrinthUnreachable" });
    await pending;
  });
  expect(current.resources).toEqual([fresh]);
  expect(current.canUseProject(fresh)).toBe(true);
  expect(current.hasMore).toBe(false);
  expect(current.focusId).toBeUndefined();
  expect(current.versionsError).toBe("");
});

it("installs a bound instance's row directly and remembers it as added", async () => {
  options = { boundInstance: {
    id: "fixture", name: "Fixture", versionId: "1.21.1", gameDirectory: "C:\\Fixture",
    createdAt: "2026-01-01T00:00:00Z", category: "", notes: "", totalPlayTime: 0,
    iconPath: null, loader: "fabric", loaderVersion: "0.16.9",
  } as Instance };
  const dispatched = vi.mocked(command).getMockImplementation()!;
  vi.mocked(command).mockImplementation(async (name, args) => {
    if (name === "resolve_resource_targets") return {
      projectId: "old-mod", title: "Old mod", projectType: "mod", manifestUnavailable: false,
      targets: [{ kind: "instance", instanceId: "fixture", versionId: "1.21.1", name: "Fixture",
        gameVersion: "1.21.1", loader: "fabric", compatible: true }],
    };
    if (name === "reserve_resource_task") return "bound-task";
    if (name === "install_resource") return { name: "Old mod", fileName: "old.jar", path: "fixture/old.jar" };
    return dispatched(name, args);
  });
  await render();
  expect(current.installingKey).toBeUndefined();
  await act(async () => { await current.installProject(project); });
  await flush();
  expect(command).toHaveBeenCalledWith("install_resource", {
    projectId: "old-mod", versionId: "1.21.1", instanceId: "fixture", resourceType: "mod", taskId: "bound-task",
  });
  expect(current.isInstalled(project)).toBe(true);
  expect(current.installingKey).toBeUndefined();
});
