import { describe, expect, it } from "vitest";
import { filterSupportRows, mergeSupportRows, supportPreview, withModSupport } from "./modSupport";
import type { ModSupportRow } from "./types";

const row = (gameVersion: string, ...loaders: string[]): ModSupportRow => ({ gameVersion, loaders });

describe("withModSupport", () => {
  it("enriches just the confirmed favorite without promoting unrelated index pairs", () => {
    const original = {
      project_id: "sodium", project_type: "mod", slug: "sodium", title: "Sodium", description: "",
      author: "fixture", downloads: 10, icon_url: null, versions: ["1.21.1", "1.20.4"],
      loaders: ["fabric", "forge", "quilt"],
      loaders_by_version: { "1.21.1": ["fabric"], "1.20.4": ["forge", "quilt"] },
      indexed_loaders_by_version: { "1.20.4": ["forge", "quilt"] },
    };
    const updated = withModSupport(original, [row("1.20.4", "forge"), row("1.19.4", "quilt")]);
    expect(updated.versions).toEqual(["1.21.1", "1.20.4", "1.19.4"]);
    expect(updated.loaders_by_version?.["1.21.1"]).toEqual(["fabric"]);
    expect(updated.loaders_by_version?.["1.19.4"]).toEqual(["quilt"]);
    expect(updated.indexed_loaders_by_version?.["1.20.4"]).toEqual(["quilt"]);
    expect(original.versions).toEqual(["1.21.1", "1.20.4"]);
    expect(original.indexed_loaders_by_version["1.20.4"]).toEqual(["forge", "quilt"]);
  });
});

describe("supportPreview", () => {
  it("orders releases and previews by version number and stage without truncating or filling gaps", () => {
    expect(supportPreview([
      "1.21.9", "1.20.1", "26.4-rc-1", "1.21.10", "26.4-snapshot-9",
      "26.4-pre-2", "26.4.1", "26.4", "26.4-snapshot-10", "1.7.10", "26.10",
    ])).toEqual([
      "26.10", "26.4.1", "26.4", "26.4-rc-1", "26.4-pre-2", "26.4-snapshot-10",
      "26.4-snapshot-9", "1.21.10", "1.21.9", "1.20.1", "1.7.10",
    ]);
  });

  it("keeps weekly snapshots, legacy ids, special releases and unfamiliar names", () => {
    const versions = ["b1.7.3", "24w14potato", "rd-132211", "a1.2.6", "25w10a", "1.2.5", "c0.30_01c"];
    expect(supportPreview(versions)).toEqual([
      "1.2.5", "25w10a", "24w14potato", "b1.7.3", "a1.2.6", "c0.30_01c", "rd-132211",
    ]);
    const unusual = ["1.RV-Pre1", "3D Shareware v1.34", "23w13a_or_b", "Combat Test 8c", "Future Edition"];
    expect(supportPreview(unusual)).toEqual(expect.arrayContaining(unusual));
  });

  it("drops metadata tags and whitespace while retaining the first spelling of each game id", () => {
    const versions = Object.freeze([
      "  1.RV-Pre1 ", "1.rv-pre1", "1.RV-Pre1", "  ", "Java 17", "java 21", "Java 1.8", "Client",
      "server", "Client Side", "Server Only", "Forge", "NeoForge", "Quilt", "FABRIC", " 1.21.1 ", "1.21.1",
    ]);
    expect(supportPreview(versions)).toEqual(["1.21.1", "1.RV-Pre1"]);
    expect(supportPreview([])).toEqual([]);
  });
});

describe("mergeSupportRows", () => {
  it("unions only loaders declared alongside each version in first-seen order", () => {
    const first = [row(" 1.21.9 ", " Forge ", "FORGE"), row("26.4", "NeoForge"), row("1.21.10", "Fabric")];
    const later = [row("1.21.9", "fabric", "forge"), row("26.4", "QUILT"), row("1.21.10", " ")];
    const original = structuredClone(first);
    const rows = mergeSupportRows([...mergeSupportRows(first), ...later]);
    expect(rows).toEqual([
      row("26.4", "neoforge", "quilt"), row("1.21.10", "fabric"), row("1.21.9", "forge", "fabric"),
    ]);
    expect(mergeSupportRows([...rows, ...first, ...later])).toEqual(rows);
    expect(first).toEqual(original);
  });

  it("retains versions without a loader and never turns an empty row into vanilla", () => {
    const rows = [row("  ", "fabric"), row("Java 21", "forge"), row("Server", "forge"), row("1.20.1", " ", ""),
      row("1.20.1"), row(" 24w14potato ", "Rift"), row("24W14POTATO", "rift")];
    expect(mergeSupportRows(rows)).toEqual([row("1.20.1"), row("24w14potato", "rift")]);
    expect(mergeSupportRows([])).toEqual([]);
  });

  it("ignores Java and side tags in either field while retaining uncommon loader ids", () => {
    expect(mergeSupportRows([
      row("Java 21+", "forge"), row("Client and Server", "quilt"), row("Babric", "fabric"),
      row("b1.7.3", " Server ", "JAVA 8", "Babric"), row("1.8.9", "Client Only"),
    ])).toEqual([row("1.8.9"), row("b1.7.3", "babric")]);
  });

  it("keeps the full list across pages and uses the same order for cards and rows", () => {
    const rows = Array.from({ length: 65 }, (_, i) => row("1.20." + i, "forge"));
    const merged = mergeSupportRows(rows);
    expect(merged).toHaveLength(65);
    expect(merged[0].gameVersion).toBe("1.20.64");
    expect(merged.map(r => r.gameVersion)).toEqual(supportPreview(rows.map(r => r.gameVersion)));
    expect(rows[0].gameVersion).toBe("1.20.0");
  });
});

describe("filterSupportRows", () => {
  const rows = [row("26.4.1", "neoforge"), row("1.21.10", "forge", "fabric"), row("1.21.9"), row("24w14potato", "quilt")];

  it("matches the trimmed version keyword and exact loader together, showing all declared loaders", () => {
    expect(filterSupportRows(rows, " 1.21 ", " FoRgE ")).toEqual([rows[1]]);
    expect(filterSupportRows(rows, " 24W14 ", "QUILT")).toEqual([rows[3]]);
    expect(filterSupportRows(rows, "", "forge")).toEqual([rows[1]]);
    expect(filterSupportRows(rows, "1.21", "")).toEqual([rows[1], rows[2]]);
    expect(filterSupportRows(rows, " ", " ")).toEqual(rows);
  });

  it("rejects inferred combinations, substring loaders and absent declarations", () => {
    expect(filterSupportRows(rows, "26.4", "forge")).toEqual([]);
    expect(filterSupportRows(rows, "1.21.9", "fabric")).toEqual([]);
    expect(filterSupportRows(rows, "24w", "fabric")).toEqual([]);
    expect(filterSupportRows(rows, "", "fab")).toEqual([]);
    expect(filterSupportRows(rows, "fabric", "")).toEqual([]);
  });
});
