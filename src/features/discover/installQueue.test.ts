import { describe, expect, it, vi } from "vitest";
import { command, type ResourceProject } from "../../lib/launcher";
import { checkQueue, queueItem, runBatch, toggleItem, type QueueItem } from "./installQueue";

vi.mock("../../lib/launcher", () => ({ command: vi.fn() }));
const target = { instanceId: "aurora", versionId: "fabric-1.21.1" };
function item(id: string, source: "modrinth" | "curseforge" = "modrinth"): QueueItem {
  return queueItem({ project_id: id, title: "Aurora " + id, project_type: "mod" } as ResourceProject, source, "mod")!;
}
function planner() {
  vi.mocked(command).mockReset().mockImplementation(async (name, args) => {
    const id = String(args?.projectId);
    if (name === "get_curseforge_project_versions") {
      return { versions: [{ id: "48", compatible: true }], hasMore: false };
    }
    if (id === "error") throw { code: "discover.modrinthUnreachable" };
    if (name === "resolve_resource_targets") return {
      projectId: id, projectType: "mod", manualOnly: id === "manual",
      targets: [
        { ...target, instanceId: "other", compatible: true, kind: "instance", resourceVersionId: "other",
          dependencies: [{ projectId: "core", kind: "incompatible" }] },
        { ...target, kind: "instance", compatible: id !== "blocked", resourceVersionId: id === "wrong-file" ? "25" : id === "no-file" ? null : String(args?.fileId ?? "v1"),
          dependencies: id === "legacy" ? undefined : [
            { kind: id === "conflict" ? "incompatible" : "required", projectId: "core", name: "aurora-core-1.2.jar" },
            { kind: "optional", projectId: "optional" },
          ] },
      ],
    };
    return {
      project: { project_id: id, project_type: "mod" },
      versions: [{ id: "12", compatible: false }, { id: "24", compatible: id !== "paged" }],
      hasMoreVersions: id === "paged",
      dependencies: [{ kind: "incompatible", projectId: "core" }, { kind: "required", projectId: "old" }],
    };
  });
}

describe("Aurora install queue", () => {
  it("uses source and project identity across searches and excludes packs", () => {
    const first = item("1");
    const list = toggleItem([first], item("1", "curseforge"));
    expect(list).toHaveLength(2);
    expect(toggleItem(list, item("1"))).toEqual([item("1", "curseforge")]);
    expect(queueItem(first.project, "modrinth", "modpack")).toBeUndefined();
    expect(queueItem({ ...first.project, project_type: "modpack" }, "modrinth", "mod")).toBeUndefined();
  });

  it("checks exact instance, manual files, dependency errors and both file pin types before reserving", async () => {
    planner();
    const rows = await checkQueue([item("a"), item("1", "curseforge"), item("blocked"), item("manual"), item("error")], target, () => true);
    expect(rows.map(row => row.pin)).toEqual([{ resourceVersionId: "v1" }, { fileId: 24 }, undefined, undefined, undefined]);
    expect(rows[0].required).toEqual([{ kind: "required", projectId: "core", name: "aurora-core-1.2.jar" }]);
    expect(vi.mocked(command)).toHaveBeenCalledWith("resolve_resource_targets", expect.objectContaining({ source: "curseforge", fileId: 24 }));
    expect(vi.mocked(command)).not.toHaveBeenCalledWith("reserve_resource_task", expect.anything());
    expect((await checkQueue([item("a")], { ...target, versionId: "old" }, () => true))[0].pin).toBeUndefined();
  });

  it("ignores conflicts declared by another release or instance and only reports the selected file", async () => {
    planner();
    const rows = await checkQueue([item("1", "curseforge"), item("core", "curseforge"), item("legacy")], target, () => true);
    expect(rows.map(row => row.pin)).toEqual([{ fileId: 24 }, { fileId: 24 }, { resourceVersionId: "v1" }]);
    expect(rows[0].required).toEqual([{ kind: "required", projectId: "core", name: "aurora-core-1.2.jar" }]);
    expect(rows[2].required).toEqual([]);
    expect(command).not.toHaveBeenCalledWith("get_modrinth_project_details", expect.anything());
  });

  it("pins a later compatible page and skips mismatched and missing plan files", async () => {
    planner();
    const rows = await checkQueue([item("paged", "curseforge"), item("wrong-file", "curseforge"), item("no-file")], target, () => true);
    expect(command).toHaveBeenCalledWith("get_curseforge_project_versions", { ...target, projectId: "paged", resourceType: "mod", offset: 2 });
    expect(rows.map(row => row.pin)).toEqual([{ fileId: 48 }, undefined, undefined]);
    expect(rows.slice(1).map(row => row.problem)).toEqual(["queue.unverified", "queue.unverified"]);
  });

  it("keeps conflicts local to their source and reports both affected entries", async () => {
    planner();
    const rows = await checkQueue([item("conflict"), item("core"), item("1", "curseforge")], target, () => true);
    expect(rows.map(row => Boolean(row.pin))).toEqual([false, false, true]);
    expect(rows[0].blockedBy).toEqual(["aurora-core-1.2.jar"]);
    expect(rows[1].blockedBy).toEqual(["Aurora conflict"]);
    expect(rows[2].blockedBy).toBeUndefined();
  });

  it("removes successes only, continues after errors and stops on cancellation", async () => {
    planner();
    const rows = await checkQueue(["a", "b", "c", "d", "e"].map(id => item(id)), target, () => true);
    const installed: string[] = [];
    const attempt = vi.fn(async (entry: QueueItem) => {
      if (entry.project.project_id === "b") throw { code: "resource.versionMissing" };
      if (entry.project.project_id === "d") throw { code: "download.cancelled" };
    });
    const result = await runBatch(rows, () => true, attempt, entry => installed.push(entry.key));
    expect(installed).toEqual(["modrinth:a", "modrinth:c"]);
    expect(attempt).toHaveBeenCalledTimes(4);
    expect(result.cancelled).toBe(true);
    expect(result.failures.get("modrinth:b")?.code).toBe("resource.versionMissing");
    await runBatch(rows, () => false, attempt, () => {});
    expect(attempt).toHaveBeenCalledTimes(4);
  });
});
