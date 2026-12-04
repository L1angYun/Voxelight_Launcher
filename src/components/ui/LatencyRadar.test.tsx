// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { classifyLatencyBand, LatencyRadar, layoutRadarPoints, type LatencyRadarEntry } from "./LatencyRadar";

let container: HTMLDivElement;
let root: Root;

describe("LatencyRadar", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("classifies server latency bands purely from ping status", () => {
    expect(classifyLatencyBand(undefined, undefined)).toBe("unknown");
    expect(classifyLatencyBand(false, 20)).toBe("offline");
    expect(classifyLatencyBand(true, 45)).toBe("good");
    expect(classifyLatencyBand(true, 110)).toBe("fair");
    expect(classifyLatencyBand(true, 260)).toBe("slow");
  });

  it("caps plotted entries at 8 and keeps faster bands higher on the radar", () => {
    const entries: LatencyRadarEntry[] = Array.from({ length: 10 }, (_, index) => ({
      id: String(index),
      name: `Server ${index}`,
      online: true,
      latencyMs: index === 0 ? 30 : 250,
    }));
    const points = layoutRadarPoints(entries);
    expect(points).toHaveLength(8);
    expect(points[0].band).toBe("good");
    expect(points[1].band).toBe("slow");
    expect(points[0].yPct).toBeLessThan(points[1].yPct);
  });

  it("keeps the high-contrast text fallback out of the normal DOM and keeps the full name on the visible node", async () => {
    const name = "Community Survival & Creative Building Server — Europe West With A Very Long But Valid Name";
    await act(async () => {
      root.render(
        createElement(LatencyRadar, {
          title: "Latency overview",
          entries: [{ id: "0", name, online: false }],
          onSelect: vi.fn(),
          statusText: () => "Offline",
        }),
      );
    });
    // The high-contrast text fallback is only rendered when it can be shown: a
    // permanently hidden duplicate shadowed the visible inventory for text
    // queries, while the visible node still exposes the full name.
    expect(container.querySelector(".vx-latency-radar__hc-list")).toBeNull();
    const node = container.querySelector(".vx-latency-radar__node")!;
    expect(node.getAttribute("aria-label")).toContain(name);
    expect(node.getAttribute("title")).toContain(name);
  });

  it("selects nodes, exposes aria-pressed, and arms sweep on scanKey", async () => {
    const onSelect = vi.fn();
    const entries: LatencyRadarEntry[] = [
      { id: "0", name: "Alpha", online: true, latencyMs: 28 },
      { id: "1", name: "Beta", online: false },
    ];

    await act(async () => {
      root.render(
        createElement(LatencyRadar, {
          title: "Latency overview",
          entries,
          selectedId: "0",
          scanKey: 1,
          onSelect,
          statusText: (entry) => entry.online ? `${entry.latencyMs} ms` : "Offline",
        }),
      );
    });

    expect(container.querySelector('.vx-latency-radar__sweep[data-sweeping="true"]')).not.toBeNull();
    const nodes = [...container.querySelectorAll<HTMLButtonElement>(".vx-latency-radar__node")];
    expect(nodes).toHaveLength(2);
    expect(nodes[0].getAttribute("aria-pressed")).toBe("true");
    expect(nodes[1].getAttribute("aria-pressed")).toBe("false");

    await act(async () => nodes[1].click());
    expect(onSelect).toHaveBeenCalledWith("1");
  });
});
