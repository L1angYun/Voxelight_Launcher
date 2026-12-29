// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { LauncherError } from "../../lib/errors";
import { command } from "../../lib/launcher";
import type { ModSupportPage, ModSupportRow, ResourceSource } from "./types";
import { useModSupport } from "./useModSupport";

vi.mock("../../lib/launcher", () => ({ command: vi.fn() }));

const first = { gameVersion: "1.21.1", loaders: ["fabric"] };
const older = { gameVersion: "1.12.2", loaders: ["forge"] };
const idle = { rows: [], loading: false, loadingMore: false, error: "", moreError: "", hasMore: false, limited: false };
let root: Root;
let current: ReturnType<typeof useModSupport>;
const renders: typeof current[] = [];

function Probe({ source, projectId }: { source: ResourceSource; projectId?: string }) {
  current = useModSupport(source, projectId);
  renders.push(current);
  return null;
}

async function show(projectId?: string, source: ResourceSource = "modrinth") {
  renders.length = 0;
  await act(async () => root.render(<StrictMode><Probe source={source} projectId={projectId} /></StrictMode>));
}

function page(versions: ModSupportRow[], nextOffset: number | null = null, limited = false): ModSupportPage {
  return { versions, nextOffset, limited };
}

function pending() {
  let resolve!: (result: ModSupportPage) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<ModSupportPage>((yes, no) => { resolve = yes; reject = no; });
  vi.mocked(command).mockReturnValueOnce(promise);
  return { resolve, reject };
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.mocked(command).mockReset();
  root = createRoot(document.createElement("div"));
});
afterEach(() => { act(() => root.unmount()); });

it("requests one first page in StrictMode with only the source, project and raw offset", async () => {
  const request = pending();
  await show("abc");
  expect(current).toMatchObject({ ...idle, loading: true });
  await show("abc");
  await act(async () => { current.loadMore(); current.retry(); });
  expect(vi.mocked(command).mock.calls).toEqual([["get_mod_support", { source: "modrinth", projectId: "abc", offset: 0 }]]);
  await act(async () => request.resolve(page([older, first, older], 50)));
  expect(current).toMatchObject({ ...idle, rows: [first, older], hasMore: true });
  expect(command).toHaveBeenCalledTimes(1);
});

it("stays idle without a project, clears every field on close and blocks stale actions", async () => {
  await show();
  await show("", "curseforge");
  await act(async () => { current.retry(); current.loadMore(); });
  expect(current).toMatchObject(idle);
  expect(command).not.toHaveBeenCalled();
  vi.mocked(command).mockResolvedValueOnce(page([first], 50, true));
  await show("42", "curseforge");
  const previous = current;
  expect(previous).toMatchObject({ rows: [first], hasMore: true, limited: true });
  await show();
  expect(renders[0]).toMatchObject(idle);
  expect(current).toMatchObject(idle);
  await act(async () => { previous.loadMore(); previous.retry(); });
  expect(command).toHaveBeenCalledTimes(1);
});

it("only advances on demand across empty raw pages and merges declarations across files", async () => {
  vi.mocked(command).mockResolvedValueOnce(page([], 50));
  await show("42", "curseforge");
  expect(current).toMatchObject({ ...idle, hasMore: true });
  const second = pending();
  await act(async () => { current.loadMore(); current.loadMore(); });
  expect(current).toMatchObject({ ...idle, hasMore: true, loadingMore: true });
  expect(command).toHaveBeenCalledTimes(2);
  await act(async () => second.resolve(page([first], 100, true)));
  expect(current).toMatchObject({ ...idle, rows: [first], hasMore: true, limited: true });
  expect(command).toHaveBeenCalledTimes(2);
  vi.mocked(command).mockResolvedValueOnce(page([older, first, { gameVersion: "1.21.1", loaders: ["quilt"] }]));
  await act(async () => current.loadMore());
  expect(current.rows).toEqual([{ gameVersion: "1.21.1", loaders: ["fabric", "quilt"] }, older]);
  expect(current).toMatchObject({ limited: true, hasMore: false, loadingMore: false });
  await act(async () => current.loadMore());
  expect(vi.mocked(command).mock.calls).toEqual([0, 50, 100].map(offset =>
    ["get_mod_support", { source: "curseforge", projectId: "42", offset }]));
});

it("keeps the first-page error code and retries once from zero", async () => {
  vi.mocked(command).mockRejectedValueOnce(new LauncherError("auth.serviceKeyMissing", {}, "detail"));
  await show("18", "curseforge");
  expect(current).toMatchObject({ ...idle, error: "auth.serviceKeyMissing" });
  const retry = pending();
  await act(async () => { current.loadMore(); current.retry(); current.retry(); });
  expect(current).toMatchObject({ ...idle, loading: true });
  expect(command).toHaveBeenCalledTimes(2);
  expect(command).toHaveBeenLastCalledWith("get_mod_support", { source: "curseforge", projectId: "18", offset: 0 });
  await act(async () => retry.resolve(page([first])));
  expect(current).toMatchObject({ ...idle, rows: [first] });
});

it("keeps visible rows and retries the same raw offset after a later page fails", async () => {
  vi.mocked(command).mockResolvedValueOnce(page([first], 73, true))
    .mockRejectedValueOnce({ code: "discover.modrinthRateLimited", detail: "request failed" });
  await show("abc");
  await act(async () => current.loadMore());
  expect(current).toMatchObject({ ...idle, rows: [first], limited: true, hasMore: true, moreError: "discover.modrinthRateLimited" });
  const retry = pending();
  await act(async () => { current.loadMore(); current.loadMore(); });
  expect(current).toMatchObject({ ...idle, rows: [first], limited: true, loadingMore: true, hasMore: true });
  expect(vi.mocked(command).mock.calls.map(([, args]) => args?.offset)).toEqual([0, 73, 73]);
  await act(async () => retry.resolve(page([older])));
  expect(current).toMatchObject({ ...idle, rows: [first, older], limited: true });
});

it.each([0, 49, 50, 50.5, Number.MAX_SAFE_INTEGER + 1])("marks partial data at an invalid next offset of %s", async offset => {
  vi.mocked(command).mockResolvedValueOnce(page([first], 50)).mockResolvedValueOnce(page([older], offset));
  await show("abc");
  await act(async () => current.loadMore());
  expect(current).toMatchObject({ ...idle, rows: [first, older], limited: true });
  await act(async () => current.loadMore());
  expect(command).toHaveBeenCalledTimes(2);
});

it("never displays the previous row on a source switch, even with the same project ID", async () => {
  vi.mocked(command).mockResolvedValueOnce(page([first], 20, true));
  await show("123");
  const previous = current;
  const cf = pending();
  await show("123", "curseforge");
  expect(renders[0]).toMatchObject({ ...idle, loading: true });
  await act(async () => cf.resolve(page([older], 50)));
  await act(async () => previous.loadMore());
  expect(current).toMatchObject({ ...idle, rows: [older], hasMore: true });
  expect(command).toHaveBeenCalledTimes(2);
  expect(command).toHaveBeenLastCalledWith("get_mod_support", { source: "curseforge", projectId: "123", offset: 0 });
});

it("ignores the first request after closing and reopening the same project", async () => {
  const stale = pending();
  await show("abc");
  await show();
  const fresh = pending();
  await show("abc");
  expect(command).toHaveBeenCalledTimes(2);
  await act(async () => stale.resolve(page([first], 12, true)));
  expect(current).toMatchObject({ ...idle, loading: true });
  await act(async () => fresh.resolve(page([older])));
  expect(current).toMatchObject({ ...idle, rows: [older] });
});

it("a late page error cannot unlock a new project's pending page or replace its data", async () => {
  vi.mocked(command).mockResolvedValueOnce(page([first], 31));
  await show("a");
  const stale = pending();
  await act(async () => current.loadMore());
  vi.mocked(command).mockResolvedValueOnce(page([older], 47));
  await show("b");
  const fresh = pending();
  await act(async () => current.loadMore());
  expect(command).toHaveBeenCalledTimes(4);
  await act(async () => stale.reject({ code: "discover.modrinthRateLimited" }));
  expect(current).toMatchObject({ ...idle, rows: [older], loadingMore: true, hasMore: true });
  await act(async () => current.loadMore());
  expect(command).toHaveBeenCalledTimes(4);
  expect(command).toHaveBeenLastCalledWith("get_mod_support", { source: "modrinth", projectId: "b", offset: 47 });
  await act(async () => fresh.resolve(page([])));
  expect(current).toMatchObject({ ...idle, rows: [older] });
});
