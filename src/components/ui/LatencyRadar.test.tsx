// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { parse, type Rule } from "postcss";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { classifyLatency } from "../../features/multiplayer/latency";
import {
  LatencyRadar,
  MAX_RADAR_NODES,
  hasQueriedServers,
  layoutRadarPoints,
  type LatencyRadarEntry,
} from "./LatencyRadar";

let container: HTMLDivElement;
let root: Root;

const defaultMetric = (entry: LatencyRadarEntry) => {
  if (entry.online === undefined) return "Unchecked";
  if (!entry.online) return "Offline";
  return entry.latencyMs !== undefined ? `${entry.latencyMs} ms` : "Online";
};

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

describe("LatencyRadar", () => {
  it("returns null for an empty entry list", async () => {
    await act(async () =>
      root.render(
        <LatencyRadar
          entries={[]}
          onSelect={() => {}}
          title="Latency overview"
          idleHint="Check status on a server to probe latency"
          metricText={defaultMetric}
        />,
      ),
    );
    expect(container.querySelector(".vx-latency-radar")).toBeNull();
  });

  it("renders a compact idle bar before any server is queried", async () => {
    const entries: LatencyRadarEntry[] = [
      { id: "0", name: "Alpha" },
      { id: "1", name: "Beta" },
    ];
    expect(hasQueriedServers(entries)).toBe(false);

    await act(async () =>
      root.render(
        <LatencyRadar
          entries={entries}
          selectedId="0"
          onSelect={() => {}}
          title="Latency overview"
          idleHint="Check status on a server to probe latency"
          metricText={defaultMetric}
        />,
      ),
    );

    const radar = container.querySelector<HTMLElement>(".vx-latency-radar")!;
    expect(radar.dataset.state).toBe("idle");
    expect(radar.classList.contains("vx-panel")).toBe(true);
    expect(radar.getAttribute("aria-label")).toBe("Latency overview");
    expect(radar.querySelector(".vx-latency-radar__title")?.textContent).toBe("Latency overview");
    expect(radar.querySelector(".vx-latency-radar__idle-hint")?.textContent).toBe(
      "Check status on a server to probe latency",
    );
    expect(radar.querySelector(".vx-latency-radar__idle-strip")?.getAttribute("aria-hidden")).toBe("true");
    expect(radar.querySelector(".vx-latency-radar__stage")).toBeNull();
  });

  it("caps radar nodes at 8 and places all 4 vertical bands aligned with classifyLatency", () => {
    const entries: LatencyRadarEntry[] = [
      { id: "fast", name: "Fast", online: true, latencyMs: 42 },
      { id: "online-no-ms", name: "NoMs", online: true },
      { id: "mid", name: "Mid", online: true, latencyMs: 95 },
      { id: "slow", name: "Slow", online: true, latencyMs: 240 },
      { id: "down", name: "Down", online: false },
      { id: "unchecked", name: "Unchecked" },
      { id: "s7", name: "S7", online: true, latencyMs: 12 },
      { id: "s8", name: "S8", online: true, latencyMs: 60 },
      { id: "s9", name: "S9", online: true, latencyMs: 80 },
      { id: "s10", name: "S10", online: false },
    ];

    expect(MAX_RADAR_NODES).toBe(8);
    expect(hasQueriedServers(entries)).toBe(true);
    const points = layoutRadarPoints(entries);
    expect(points).toHaveLength(8);
    expect(points.map((point) => point.id)).not.toContain("s9");
    expect(points.map((point) => point.id)).not.toContain("s10");

    expect(points[0].band).toBe(classifyLatency(true, 42));
    expect(points[0].yPct).toBe(20);
    expect(points[1].band).toBe(classifyLatency(true, undefined));
    expect(points[1].yPct).toBe(20);
    expect(points[2].band).toBe(classifyLatency(true, 95));
    expect(points[2].yPct).toBe(38);
    expect(points[3].band).toBe(classifyLatency(true, 240));
    expect(points[3].yPct).toBe(54);
    expect(points[4].band).toBe(classifyLatency(false, undefined));
    expect(points[4].yPct).toBe(68);
    expect(points[5].band).toBe(classifyLatency(undefined, undefined));
    expect(points[5].yPct).toBe(68);
    expect(points[7].yPct).toBe(20);

    expect(layoutRadarPoints([{ id: "solo", name: "Solo", online: true, latencyMs: 20 }])[0].xPct).toBe(50);
  });

  it("renders active stage with hub, 4-state arcs/dots, sweep, server names, metrics, and clickable nodes & HC chips", async () => {
    const onSelect = vi.fn();
    const entries: LatencyRadarEntry[] = [
      { id: "0", name: "Alpha", online: true, latencyMs: 36 },
      { id: "1", name: "Bravo", online: true, latencyMs: 210 },
      { id: "2", name: "Charlie", online: false },
      { id: "3", name: "Delta" },
    ];

    await act(async () =>
      root.render(
        <LatencyRadar
          entries={entries}
          selectedId="0"
          onSelect={onSelect}
          title="Latency overview"
          idleHint="Check status on a server to probe latency"
          metricText={defaultMetric}
          scanKey={2}
        />,
      ),
    );

    const radar = container.querySelector<HTMLElement>(".vx-latency-radar")!;
    expect(radar.dataset.state).toBe("active");
    expect(radar.classList.contains("vx-panel")).toBe(false);
    expect(radar.querySelector(".vx-latency-radar__legend")?.textContent).toBe("Alpha — 36 ms");

    const hub = radar.querySelector(".vx-latency-radar__stage > .vx-latency-radar__hub")!;
    expect(hub.getAttribute("aria-hidden")).toBe("true");

    const arcs = [...radar.querySelectorAll("path.vx-latency-radar__arc")];
    expect(arcs.map((arc) => arc.getAttribute("data-state"))).toEqual(["good", "slow", "offline", "unknown"]);
    for (const arc of arcs) {
      expect(arc.getAttribute("d")).toMatch(/^M 50 90 Q /);
    }

    const sweep = radar.querySelector(".vx-latency-radar__sweep")!;
    expect(sweep.getAttribute("data-sweeping")).toBe("true");
    expect(sweep.getAttribute("aria-hidden")).toBe("true");

    const nodes = [...radar.querySelectorAll<HTMLButtonElement>("button.vx-latency-radar__node")];
    expect(nodes).toHaveLength(4);
    expect(nodes[0].getAttribute("aria-pressed")).toBe("true");
    expect(nodes[1].getAttribute("aria-pressed")).toBe("false");
    expect(nodes[0].querySelector(".vx-latency-radar__name")?.textContent).toBe("Alpha");
    expect(nodes[0].querySelector(".vx-latency-radar__metric")?.textContent).toBe("36 ms");
    expect(nodes[1].querySelector(".vx-latency-radar__metric")?.textContent).toBe("210 ms");
    expect(nodes[2].querySelector(".vx-latency-radar__metric")?.textContent).toBe("Offline");
    expect(nodes[3].querySelector(".vx-latency-radar__metric")?.textContent).toBe("Unchecked");
    expect(nodes.map((n) => n.querySelector(".vx-latency-radar__dot")?.getAttribute("data-state"))).toEqual([
      "good",
      "slow",
      "offline",
      "unknown",
    ]);

    const hcList = radar.querySelector<HTMLElement>(".vx-latency-radar__hc-list")!;
    expect(hcList.hasAttribute("aria-hidden")).toBe(false);
    const hcChips = [...hcList.querySelectorAll<HTMLButtonElement>("button.vx-latency-radar__hc-chip")];
    expect(hcChips).toHaveLength(4);
    expect(hcChips[0].getAttribute("aria-pressed")).toBe("true");
    expect(hcChips[2].querySelector(".vx-latency-radar__hc-name")?.textContent).toBe("Charlie");
    expect(hcChips[2].querySelector(".vx-latency-radar__hc-metric")?.textContent).toBe("Offline");

    await act(async () => nodes[1].click());
    expect(onSelect).toHaveBeenCalledWith("1");

    await act(async () => hcChips[2].click());
    expect(onSelect).toHaveBeenCalledWith("2");
  });

  it("obeys CSS layer, motion, token, R16, and i18n guardrails across all 7 locales", () => {
    const css = readFileSync("src/components/ui/latency-radar.css", "utf8");
    const sheet = parse(css);

    expect(css).not.toContain('data-motion="static"');
    expect(css).not.toContain("--danger");
    expect(css).toContain("--duration-sweep");

    sheet.walkAtRules("layer", (layerRule) => {
      expect(["primitives", "overrides"]).toContain(layerRule.params.trim());
    });
    sheet.walkRules((rule: Rule) => {
      const hasPressed = rule.selectors.some((s) => s.includes('[aria-pressed="true"]'));
      if (!hasPressed) return;
      rule.walkDecls((decl) => {
        if (decl.value.includes("--accent")) {
          expect(decl.value).toContain("--accent-ink");
        }
      });
    });

    const locales = ["en-US", "es-ES", "ja-JP", "ko-KR", "ru-RU", "zh-CN", "zh-TW"];
    for (const locale of locales) {
      const json = JSON.parse(readFileSync(`src/i18n/locales/${locale}/multiplayer.json`, "utf8")) as Record<string, unknown>;
      for (const key of ["radarTitle", "radarIdleHint", "nodeOffline", "nodeUnknown"]) {
        const value = json[key];
        expect(typeof value, `${locale}/${key}`).toBe("string");
        expect(String(value).trim().length, `${locale}/${key}`).toBeGreaterThan(0);
        expect(String(value), `${locale}/${key}`).not.toMatch(/[·•]/u);
      }
    }
  });
});
