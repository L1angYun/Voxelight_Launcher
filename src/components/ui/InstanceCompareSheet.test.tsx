// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  computeCompareRows,
  InstanceCompareSheet,
  type CompareFieldSpec,
  type CompareInstanceColumn,
} from "./InstanceCompareSheet";

let container: HTMLDivElement;
let root: Root;

const fields: CompareFieldSpec[] = [
  { key: "version", label: "Version" },
  { key: "loader", label: "Loader" },
  { key: "playtime", label: "Playtime" },
  { key: "lastPlayed", label: "Last played" },
  { key: "memory", label: "Memory" },
];

const columns: CompareInstanceColumn[] = [
  {
    id: "a",
    name: "Fabric 1.21",
    values: { version: "1.21.1", loader: "Fabric 0.16.9", playtime: "2 h", lastPlayed: "Today", memory: "4096 MB" },
  },
  {
    id: "b",
    name: "Vanilla 1.21",
    values: { version: "1.21.1", loader: "Vanilla", playtime: "0 m", lastPlayed: "Never", memory: "Auto" },
  },
  {
    id: "c",
    name: "NeoForge 1.21",
    values: { version: "1.21.1", loader: "NeoForge", playtime: "2 h", lastPlayed: "Yesterday", memory: "4096 MB" },
  },
];

describe("InstanceCompareSheet", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    HTMLDialogElement.prototype.showModal ??= function showModal() {
      this.open = true;
    };
    HTMLDialogElement.prototype.close ??= function close() {
      this.open = false;
    };
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    document.querySelectorAll("dialog").forEach((dialog) => dialog.remove());
  });

  it("flags cells that differ from the pinned baseline column", () => {
    const rows = computeCompareRows(columns.slice(0, 2), "a", fields);
    expect(rows[0].cells.map((cell) => cell.diff)).toEqual([false, false]); // both 1.21.1
    expect(rows[1].cells.map((cell) => cell.diff)).toEqual([false, true]); // Fabric vs Vanilla
  });

  it("allows re-pinning another column as baseline inside the compare dialog", async () => {
    await act(async () => {
      root.render(
        createElement(InstanceCompareSheet, {
          open: true,
          onOpenChange: vi.fn(),
          title: "Compare instances",
          description: "Inspect configuration differences.",
          selectHint: "Select 2 to 3 instances",
          closeLabel: "Close",
          pinBaselineLabel: "Pin baseline",
          baselineLabel: "Baseline",
          differsLabel: "Differs from baseline",
          instances: columns,
          fields,
        }),
      );
    });

    const pins = [...document.querySelectorAll<HTMLButtonElement>(".vx-compare-pin")];
    const loaderCells = [...container.querySelectorAll("tbody tr:nth-child(2) td")];
    const diffLabels = () => loaderCells.map((cell) => cell.querySelector(".sr-only")?.textContent?.trim());
    expect(pins).toHaveLength(3);
    expect(pins[0].getAttribute("aria-pressed")).toBe("true");
    expect(pins[1].getAttribute("aria-pressed")).toBe("false");
    expect(diffLabels()).toEqual([undefined, "Differs from baseline", "Differs from baseline"]);

    await act(async () => pins[1].click());
    expect(pins[1].getAttribute("aria-pressed")).toBe("true");
    expect(pins[0].getAttribute("aria-pressed")).toBe("false");
    expect(diffLabels()).toEqual(["Differs from baseline", undefined, "Differs from baseline"]);
  });
});
