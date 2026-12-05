// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  computeCompareRows,
  InstanceCompareSheet,
  type CompareFieldSpec,
  type CompareInstanceColumn,
} from "./InstanceCompareSheet";

const compareCss = readFileSync("src/components/ui/instance-compare-sheet.css", "utf8");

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

  it("keeps both pressed chips out of the disabled style at the minimum of two instances", async () => {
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
          instances: columns.slice(0, 2),
          fields,
        }),
      );
    });
    const chips = [...document.querySelectorAll<HTMLButtonElement>(".vx-compare-chip")];
    expect(chips).toHaveLength(2);
    for (const chip of chips) {
      expect(chip.getAttribute("aria-pressed")).toBe("true");
      expect(chip.hasAttribute("disabled")).toBe(false);
      expect(chip.getAttribute("aria-disabled")).toBe("true");
      expect(chip.querySelector("svg")).not.toBeNull();
    }
    // Clicking a pressed chip at the minimum is a no-op, not a deselection.
    await act(async () => chips[0].click());
    expect(chips[0].getAttribute("aria-pressed")).toBe("true");
  });

  it("stacks the column head and fixes the table so a long name ellipsizes inside its column", () => {
    const head = /\.vx-compare-col-head\s*\{([^}]*)\}/.exec(compareCss)?.[1] ?? "";
    expect(head).toMatch(/flex-direction:\s*column;/);
    expect(head).toMatch(/align-items:\s*flex-start;/);
    expect(head).toMatch(/justify-content:\s*flex-start;/);
    expect(head).toMatch(/gap:\s*var\(--space-1\);/);
    const table = /\.vx-compare-table\s*\{([^}]*)\}/.exec(compareCss)?.[1] ?? "";
    expect(table).toMatch(/table-layout:\s*fixed;/);
    expect(compareCss).toMatch(/\.vx-compare-table thead th:first-child\s*\{[^}]*width:\s*140px;/);
    const name = /\.vx-compare-col-name\s*\{([^}]*)\}/.exec(compareCss)?.[1] ?? "";
    expect(name).not.toMatch(/max-width/);
    const pressed = /\.vx-compare-chip\[aria-pressed="true"\]\s*\{([^}]*)\}/.exec(compareCss)?.[1] ?? "";
    expect(pressed).toMatch(/background:\s*var\(--fill-selected\);/);
    expect(pressed).toMatch(/border-color:\s*var\(--border-control\);/);
    expect(pressed).toMatch(/opacity:\s*1;/);
    expect(compareCss).toMatch(/\.vx-compare-chip\[aria-pressed="true"\] > svg\s*\{[^}]*color:\s*var\(--accent-ink\);/);
    const dimmed = /\.vx-compare-chip:not\(\[aria-pressed="true"\]\):disabled\s*\{([^}]*)\}/.exec(compareCss)?.[1] ?? "";
    // L-23: disabled text is a colour rung, never element opacity.
    expect(dimmed).toMatch(/color:\s*var\(--text-disabled\);/);
    expect(dimmed).toMatch(/opacity:\s*1;/);
  });

  it("stacks an icon above each column name and starts from the tray's picked columns", async () => {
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
          instances: columns.map((column) => ({
            ...column,
            icon: createElement("span", { className: `compare-test-icon-${column.id}` }),
          })),
          fields,
          initialSelection: ["b", "c"],
        }),
      );
    });
    const heads = [...document.querySelectorAll(".vx-compare-col-head")];
    expect(heads).toHaveLength(2);
    expect(heads[0].firstElementChild?.getAttribute("class")).toBe("vx-compare-col-icon");
    expect(document.querySelectorAll(".vx-compare-col-icon > span")).toHaveLength(2);
    const chips = [...document.querySelectorAll<HTMLButtonElement>(".vx-compare-chip")];
    expect(chips.filter((chip) => chip.getAttribute("aria-pressed") === "true").map((chip) => chip.textContent))
      .toEqual(["Vanilla 1.21", "NeoForge 1.21"]);
    expect(compareCss).toMatch(/\.vx-compare-col-name \{[^}]*white-space: normal;/s);
    expect(compareCss).toMatch(/\.vx-compare-cell\[data-diff="true"\] \.vx-compare-cell__value \{[^}]*background: var\(--accent-soft\);[^}]*font-weight: var\(--weight-strong\);/s);
  });

  it("renders the integrated fluted band with aria-hidden and omits .vx-fluted-accent", async () => {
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

    expect(document.querySelector(".vx-fluted-accent")).toBeNull();
    const band = document.querySelector("dialog.vx-compare-dialog .vx-fluted-band");
    expect(band).not.toBeNull();
    expect(band?.getAttribute("aria-hidden")).toBe("true");
  });
});
