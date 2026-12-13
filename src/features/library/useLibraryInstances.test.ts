// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import type { TFunction } from "i18next";
import type { Config, Instance } from "../../lib/launcher";
import {
  applyLibraryFilter,
  baseGameVersion,
  buildLibraryFolders,
  folderDisplayName,
  groupLibraryInstances,
  instanceGroupId,
  isOfficialFolderPath,
  matchesLibraryQuery,
  moveFolder,
  nextActiveFolder,
  normalizeFolderKey,
  pclVersionKind,
  pclVersionLine,
  sortLibraryInstances,
} from "./useLibraryInstances";

const t = ((key: string) => key) as unknown as TFunction;

function instance(overrides: Partial<Instance> = {}): Instance {
  return {
    id: "instance",
    name: "Survival",
    versionId: "1.21.1",
    gameDirectory: "C:\\Games\\.minecraft\\versions\\Survival",
    createdAt: "2026-01-01T00:00:00Z",
    category: "",
    notes: "",
    totalPlayTime: 0,
    loader: "vanilla",
    loaderVersion: "",
    ...overrides,
  };
}

function config(overrides: Partial<Config> = {}): Pick<Config, "gameDirectory" | "gameFolders"> {
  return {
    gameDirectory: "C:\\Games\\.minecraft",
    gameFolders: [
      { path: "C:\\Games\\.minecraft", label: "", active: true },
      { path: "D:\\PCL\\.minecraft", label: "PCL", active: false },
    ],
    ...overrides,
  };
}

describe("library folders", () => {
  it("compares folder paths the way the backend stores them", () => {
    expect(normalizeFolderKey(" C:\\Games\\.minecraft\\ ")).toBe("c:/games/.minecraft");
    expect(isOfficialFolderPath("C:\\SyntheticFixture\\AppData\\Roaming\\.minecraft")).toBe(true);
    expect(isOfficialFolderPath("D:\\Games\\.minecraft")).toBe(false);
  });

  it("names an unlabelled built-in row and keeps user names", () => {
    expect(folderDisplayName("D:\\Games\\.minecraft", "", t)).toBe("library:folderBuiltIn.voxelight");
    expect(folderDisplayName("C:\\Users\\x\\AppData\\Roaming\\.minecraft", "", t)).toBe("library:folderBuiltIn.official");
    expect(folderDisplayName("D:\\Games\\.minecraft", "Adventure", t)).toBe("Adventure");
  });

  it("builds one row per configured folder in saved order with backend counts", () => {
    const rows = buildLibraryFolders(
      config(),
      new Map([
        ["c:/games/.minecraft", { path: "c:/games/.minecraft", instances: 4, available: true }],
        ["d:/pcl/.minecraft", { path: "d:/pcl/.minecraft", instances: 2, available: false }],
      ]),
      [instance()],
      t,
    );
    expect(rows.map((row) => row.path)).toEqual(["C:\\Games\\.minecraft", "D:\\PCL\\.minecraft"]);
    expect(rows.map((row) => row.count)).toEqual([4, 2]);
    expect(rows.map((row) => row.current)).toEqual([true, false]);
    expect(rows.map((row) => row.builtIn)).toEqual([true, false]);
  });

  it("moves a folder and picks the next active one after a removal", () => {
    const folders = [{ path: "A" }, { path: "B" }, { path: "C" }];
    expect(moveFolder(folders, 0, 2).map((folder) => folder.path)).toEqual(["B", "C", "A"]);
    expect(moveFolder(folders, 2, 0).map((folder) => folder.path)).toEqual(["C", "A", "B"]);
    expect(nextActiveFolder(folders, "B")).toBe("C");
    expect(nextActiveFolder(folders, "C")).toBe("B");
    expect(nextActiveFolder([{ path: "A" }], "A")).toBeUndefined();
  });
});

describe("PCL version lines and groups", () => {
  it("recognises releases, snapshots, old versions and April Fools", () => {
    expect(pclVersionKind("1.21.1")).toBe("release");
    expect(pclVersionKind("24w14a")).toBe("snapshot");
    expect(pclVersionKind("1.21.1-rc-1")).toBe("snapshot");
    expect(pclVersionKind("a1.2.6")).toBe("old");
    expect(pclVersionKind("24w14potato")).toBe("aprilFools");
  });

  it("shows the base game version under a loader profile and one version line", () => {
    expect(baseGameVersion({ versionId: "fabric-loader-0.16.9-1.21.1", loader: "fabric" })).toBe("1.21.1");
    expect(baseGameVersion({ versionId: "1.21.1-forge-47.2.0", loader: "forge" })).toBe("1.21.1");
    expect(baseGameVersion({ versionId: "1.21.1-OptiFine_HD_U_J1", loader: "optifine" })).toBe("1.21.1");
    expect(baseGameVersion({ versionId: "1.21.1-OptiFine_HD_U_J1", loader: "" })).toBe("1.21.1");
    expect(pclVersionLine({ versionId: "1.21.1", loader: "fabric", loaderVersion: "0.16.9" }, t))
      .toBe("library:pclVersion.release 1.21.1 fabric 0.16.9");
    expect(pclVersionLine({ versionId: "1.21.1-OptiFine_HD_U_J1", loader: "optifine", loaderVersion: "HD U J1" }, t))
      .toBe("library:pclVersion.release 1.21.1 optifine HD U J1");
  });

  it("keeps categories exclusive and in PCL order, hiding empty groups", () => {
    const list = [
      instance({ id: "fav", category: "favorites" }),
      instance({ id: "fabric", loader: "fabric", loaderVersion: "0.16.9" }),
      instance({ id: "problem", issue: "loaderDamaged" }),
      instance({ id: "april", versionId: "24w14potato" }),
      instance({ id: "regular" }),
      instance({ id: "old", lastPlayed: "2025-01-01T00:00:00Z", totalPlayTime: 3600 }),
    ];
    expect(list.map(instanceGroupId)).toEqual([
      "favorites", "fabric", "problems", "aprilFools", "regular", "lessUsed",
    ]);
    const groups = groupLibraryInstances(list, "category", t);
    expect(groups.map((group) => group.id)).toEqual([
      "favorites", "fabric", "regular", "lessUsed", "aprilFools", "problems",
    ]);
    expect(groups.reduce((sum, group) => sum + group.instances.length, 0)).toBe(list.length);
  });

  it("groups by loader only without losing problem instances", () => {
    const groups = groupLibraryInstances([
      instance({ id: "fabric", loader: "fabric", loaderVersion: "0.16.9" }),
      instance({ id: "vanilla" }),
      instance({ id: "problem", issue: "loaderDamaged" }),
    ], "loader", t);
    expect(groups.map((group) => group.id)).toEqual(["fabric", "vanilla", "problems"]);
  });
});

describe("library listing", () => {
  it("sorts releases by game version, loader profiles among them, and other ids afterwards", () => {
    const versions = ["24w14a", "1.21.1", "fabric-loader-0.16.9-1.20.1", "1.10", "custom", "1.7.10", "24w9a", "1.9", "1.7.2", "1.20.1"];
    const rows = versions.map(versionId => instance({ id: versionId, versionId }));
    expect(sortLibraryInstances(rows, "version").map(row => row.versionId))
      .toEqual(["1.7.2", "1.7.10", "1.9", "1.10", "1.20.1", "fabric-loader-0.16.9-1.20.1", "1.21.1", "24w9a", "24w14a", "custom"]);
  });

  it("matches the query across name, version, loader and category only", () => {
    const value = instance({ name: "Survival", versionId: "1.21.1", loader: "fabric", category: "Building" });
    expect(matchesLibraryQuery(value, "")).toBe(true);
    expect(matchesLibraryQuery(value, "surv")).toBe(true);
    expect(matchesLibraryQuery(value, "1.21")).toBe(true);
    expect(matchesLibraryQuery(value, "fab")).toBe(true);
    expect(matchesLibraryQuery(value, "build")).toBe(true);
    expect(matchesLibraryQuery(value, "missing")).toBe(false);
  });

  it("filters running, attention and recent views against live signals", () => {
    const now = Date.parse("2026-06-20T00:00:00Z");
    const running = instance({ id: "running" });
    const recent = instance({ id: "recent", lastPlayed: "2026-06-10T00:00:00Z" });
    const old = instance({ id: "old", lastPlayed: "2026-01-01T00:00:00Z" });
    const problem = instance({ id: "problem", issue: "loaderDamaged" });
    const ids = (list: Instance[]) => list.map((item) => item.id);
    expect(ids(applyLibraryFilter([running, recent, old, problem], "running", new Set(["running"]), now)))
      .toEqual(["running"]);
    expect(ids(applyLibraryFilter([running, recent, old, problem], "attention", new Set(), now)))
      .toEqual(["problem"]);
    expect(ids(applyLibraryFilter([running, recent, old, problem], "recent", new Set(), now)))
      .toEqual(["recent"]);
    expect(sortLibraryInstances([running, recent, old], "recent").map((item) => item.id))
      .toEqual(["recent", "running", "old"]);
  });
});
