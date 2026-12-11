// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse, type Rule } from "postcss";
import { act, createElement, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { createLauncherI18n } from "../../i18n";
import { derivePlayRings, InstanceRings } from "./InstanceRings";

let mockAppearance: {
  effects: "full" | "lite";
  reducedMotion: boolean;
  reducedTransparency: boolean;
  highContrast: boolean;
} = {
  effects: "full",
  reducedMotion: false,
  reducedTransparency: false,
  highContrast: false,
};

vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => mockAppearance,
}));

const NOW = new Date(2026, 10, 25, 12, 0, 0);

function dayKey(daysAgo: number): string {
  const date = new Date(NOW.getFullYear(), NOW.getMonth(), NOW.getDate());
  date.setDate(date.getDate() - daysAgo);
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
}

const playDays: Record<string, number> = {
  [dayKey(0)]: 5400,
  [dayKey(6)]: 1800,
  [dayKey(7)]: 3600,
  [dayKey(14)]: 1800,
  [dayKey(28)]: 900,
  [dayKey(55)]: 1,
  [dayKey(56)]: 999_999,
  "not-a-date": 3600,
  "2026-02-31": 3600,
  [dayKey(-1)]: 999,
};

const summary = "Played 3 h 45 min in the last 8 weeks";

let i18n: ReturnType<typeof createLauncherI18n>;
let root: Root;
let container: HTMLDivElement;

beforeEach(async () => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  mockAppearance = { effects: "full", reducedMotion: false, reducedTransparency: false, highContrast: false };
  i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

async function render(props: ComponentProps<typeof InstanceRings>) {
  await act(async () => {
    root.render(createElement(I18nextProvider, { i18n }, createElement(InstanceRings, props)));
  });
}

const ringsElement = () => container.querySelector<HTMLElement>(".vx-instance-rings");

async function finishDraw(animationName = "vx-instance-rings-draw") {
  const newest = container.querySelector<SVGCircleElement>('.vx-instance-rings__arc[data-newest="true"]')!;
  await act(async () => {
    for (const type of ["animationend", "webkitAnimationEnd"]) {
      const event = new Event(type, { bubbles: true });
      Object.defineProperty(event, "animationName", { value: animationName });
      newest.dispatchEvent(event);
    }
  });
}

describe("InstanceRings", () => {
  it("folds real local play days into eight weekly rings, newest outermost", async () => {
    await render({ playDays, now: NOW });

    const rings = ringsElement()!;
    expect(rings).not.toBeNull();
    expect(container.querySelector("canvas")).toBeNull();

    const svg = rings.querySelector<SVGSVGElement>("svg.vx-instance-rings__svg")!;
    // One fixed instrument drawn 1:1 in CSS pixels.
    expect(svg.getAttribute("viewBox")).toBe("0 0 40 40");
    expect(svg.getAttribute("width")).toBe("40");
    expect(svg.getAttribute("height")).toBe("40");

    expect(container.querySelectorAll(".vx-instance-rings__track")).toHaveLength(8);
    const arcs = [...container.querySelectorAll<SVGCircleElement>(".vx-instance-rings__arc")];
    // Only weeks 0, 3, 5, 6 and 7 hold real entries; the rest stay unlit.
    expect(arcs).toHaveLength(5);
    for (const arc of arcs) expect(arc.getAttribute("pathLength")).toBe("100");

    const newest = arcs.find((arc) => arc.dataset.newest === "true")!;
    expect(newest).toBeDefined();
    // A full week rests as a closed circle (no seam) but still draws as a dash.
    expect(newest.hasAttribute("stroke-dasharray")).toBe(false);
    expect(newest.style.getPropertyValue("--vx-ring-arc")).toBe("none");
    expect(newest.style.getPropertyValue("--vx-ring-draw")).toBe("100 100");
    // The newest week is the outermost ring; week 0 sits at the centre.
    expect(Number(newest.getAttribute("r"))).toBe(18.5);
    expect(Number(arcs[0].getAttribute("r"))).toBe(4.5);
    expect(arcs.filter((arc) => arc.getAttribute("stroke-dasharray") === "50 100")).toHaveLength(1);
    expect(arcs.filter((arc) => arc.getAttribute("stroke-dasharray") === "25 100")).toHaveLength(1);
    // A short but real week still draws one eighth rather than disappearing.
    expect(arcs.filter((arc) => arc.getAttribute("stroke-dasharray") === "12.5 100")).toHaveLength(2);
  });

  it("snaps every ring to the pixel grid and draws unlit weeks as lattice dots", async () => {
    await render({ playDays, now: NOW });
    const tracks = [...container.querySelectorAll<SVGCircleElement>(".vx-instance-rings__track")];
    const radii = tracks.map((track) => Number(track.getAttribute("r")));
    expect(radii).toEqual([4.5, 6.5, 8.5, 10.5, 12.5, 14.5, 16.5, 18.5]);
    for (const track of tracks) {
      expect(track.getAttribute("cx")).toBe("20");
      expect(track.getAttribute("cy")).toBe("20");
      expect(track.getAttribute("pathLength")).toBe("100");
      const radius = Number(track.getAttribute("r"));
      const [lead, before, dot, after] = track.getAttribute("stroke-dasharray")!.split(" ").map(Number);
      // A 1 px dot centred in its slot (the zero-length lead dash draws nothing)...
      expect(lead).toBe(0);
      expect(before).toBe(after);
      expect(dot * 2 * Math.PI * radius / 100).toBeCloseTo(1, 2);
      // ...repeated a whole multiple of eight times, so every eighth holds whole dots,
      const dots = 100 / (before + dot + after);
      expect(Math.abs(dots - Math.round(dots))).toBeLessThan(0.05);
      expect(Math.round(dots) % 8).toBe(0);
      // ...about 3 px apart.
      const pitch = 2 * Math.PI * radius / Math.round(dots);
      expect(pitch).toBeGreaterThan(2.4);
      expect(pitch).toBeLessThan(3.6);
    }
  });

  it("names the graphic once, with a hover tooltip, and adds no text to the value", async () => {
    await render({ playDays, now: NOW });
    const rings = ringsElement()!;
    expect(rings.getAttribute("role")).toBe("img");
    // The tooltip also says how to read the rings.
    expect(rings.getAttribute("title")).toBe(`${summary}\nEach ring is a week, the outermost is this week; a longer arc means more play.`);
    // The summary is the name; the title adds the legend as its description.
    expect(rings.getAttribute("aria-label")).toBe(summary);
    const svg = rings.querySelector("svg")!;
    expect(svg.getAttribute("aria-hidden")).toBe("true");
    expect(svg.hasAttribute("role")).toBe(false);
    expect(svg.hasAttribute("aria-label")).toBe(false);
    expect(svg.querySelector("title")).toBeNull();
    // Nothing leaks into the surrounding <dd> text.
    expect(container.textContent).toBe("");
  });

  it("quantises every arc to eighths of the busiest visible week", () => {
    const derived = derivePlayRings(playDays, NOW);
    expect(derived.recentSeconds).toBe(13_501);
    expect(derived.rings.map((ring) => ring.step)).toEqual([1, 0, 0, 1, 0, 2, 4, 8]);
    expect(derived.rings[7]?.arc).toBe(100);
    expect(derived.rings[6]?.arc).toBe(50);
  });

  it("renders nothing without a real ledger entry in the window", async () => {
    for (const value of [
      undefined,
      {},
      { [dayKey(56)]: 3600 },
      { [dayKey(0)]: 0, "not-a-date": 120, "2026-02-31": 60 },
    ]) {
      await act(async () => root.unmount());
      container.remove();
      container = document.createElement("div");
      document.body.append(container);
      root = createRoot(container);
      await render({ playDays: value, now: NOW });
      expect(ringsElement(), JSON.stringify(value)).toBeNull();
    }
  });

  it("draws once in the Full tier and clears the draw flag when it ends", async () => {
    await render({ playDays, now: NOW });
    expect(ringsElement()!.dataset.drawing).toBe("true");

    // Another animation ending inside the rings does not count.
    await finishDraw("something-else");
    expect(ringsElement()!.dataset.drawing).toBe("true");

    await finishDraw();
    expect(ringsElement()!.dataset.drawing).toBeUndefined();

    // Nothing later can restart it: re-rendering with the same or newer data stays still.
    await render({ playDays: { ...playDays, [dayKey(0)]: 7200 }, now: NOW });
    expect(ringsElement()!.dataset.drawing).toBeUndefined();
  });

  it("never draws in Lite, and leaving the Full tier ends a draw for good", async () => {
    mockAppearance = { effects: "lite", reducedMotion: false, reducedTransparency: false, highContrast: false };
    await render({ playDays, now: NOW });
    expect(ringsElement()!.dataset.drawing).toBeUndefined();

    await act(async () => root.unmount());
    root = createRoot(container);
    mockAppearance = { effects: "full", reducedMotion: false, reducedTransparency: false, highContrast: false };
    await render({ playDays, now: NOW });
    expect(ringsElement()!.dataset.drawing).toBe("true");

    mockAppearance = { effects: "full", reducedMotion: true, reducedTransparency: false, highContrast: false };
    await render({ playDays, now: NOW });
    expect(ringsElement()!.dataset.drawing).toBeUndefined();

    mockAppearance = { effects: "full", reducedMotion: false, reducedTransparency: false, highContrast: false };
    await render({ playDays, now: NOW });
    expect(ringsElement()!.dataset.drawing).toBeUndefined();
  });

  it("does not start the draw inside a quiet or scenic window", async () => {
    for (const [name, value] of [["data-quiet-mode", "unfocused"], ["data-scenic", "true"]] as const) {
      await act(async () => root.unmount());
      container.remove();
      const body = document.createElement("div");
      body.setAttribute(name, value);
      container = document.createElement("div");
      body.append(container);
      document.body.append(body);
      root = createRoot(container);
      await render({ playDays, now: NOW });
      expect(ringsElement()!.dataset.drawing, name).toBeUndefined();
      await act(async () => root.unmount());
      body.remove();
      container = document.createElement("div");
      document.body.append(container);
      root = createRoot(container);
    }
  });
});

describe("instance rings styles", () => {
  const css = readFileSync("src/components/ui/instance-rings.css", "utf8");
  const ast = parse(css, { from: "instance-rings.css" });
  const rules: Rule[] = [];
  ast.walkRules((rule) => { rules.push(rule); });
  const declarations = (selector: string, prop: string) => rules
    .filter((rule) => rule.selectors.map((item) => item.trim()).includes(selector))
    .flatMap((rule) => (rule.nodes ?? []).filter((node) => node.type === "decl" && node.prop === prop))
    .map((node) => (node as { value: string }).value);

  it("uses only the declared cascade layers and no dead motion selector", () => {
    const layers = new Set<string>();
    ast.walkAtRules("layer", (rule) => {
      layers.add(rule.params.trim());
    });
    expect([...layers].sort()).toEqual(["overrides", "primitives"]);
    expect(css).not.toContain('data-motion="static"');
  });

  it("is one 40 px instrument sized by the icon tile token", () => {
    expect(declarations(".vx-instance-rings", "inline-size")).toEqual(["var(--icon-tile)"]);
    expect(declarations(".vx-instance-rings", "block-size")).toEqual(["var(--icon-tile)"]);
    expect(css).not.toMatch(/@media \(min-width/);
    expect(css).not.toMatch(/(?:padding|margin|gap|inline-size|block-size):\s*\d+px/);
  });

  it("keeps the unlit dots quieter than the data arcs", () => {
    // The base (primitives) rules come first; the forced-colours ones follow later.
    expect(declarations(".vx-instance-rings__track", "stroke")[0]).toBe("var(--lattice-dot-color)");
    const [arcStroke] = declarations(".vx-instance-rings__arc", "stroke");
    expect(arcStroke).toMatch(/color-mix\(\s*in oklab,\s*var\(--accent-indicator\) var\(--vx-ring-mix, 100%\),\s*var\(--text-tertiary\)\s*\)/);
    // The arcs draw at the small icon stroke (1.25), heavier than the unlit track.
    const [trackWidth] = declarations(".vx-instance-rings__track", "stroke-width").map(Number);
    expect(declarations(".vx-instance-rings__arc", "stroke-width")).toEqual(["var(--icon-stroke-small)"]);
    expect(1.25).toBeGreaterThan(trackWidth);
  });

  it("draws the newest arc on the normal step only while React marks the single draw", () => {
    const draw = '.vx-instance-rings[data-drawing="true"] .vx-instance-rings__arc[data-newest="true"]';
    expect(declarations(draw, "animation")).toEqual(["vx-instance-rings-draw var(--duration-normal) var(--ease-out) backwards"]);
    expect(css).toMatch(/@keyframes vx-instance-rings-draw[\s\S]*?from\s*\{\s*stroke-dasharray:\s*0 100;\s*\}\s*to\s*\{\s*stroke-dasharray:\s*var\(--vx-ring-draw\);/);
    expect(declarations(".vx-instance-rings__arc", "stroke-dasharray")).toEqual(["var(--vx-ring-arc)"]);
    expect(css).not.toContain("data-animated");
    // A quiet-mode or scenic toggle must not touch `animation`: removing such
    // an override is exactly what restarted the draw on every refocus.
    for (const rule of rules) {
      for (const selector of rule.selectors) {
        expect(selector, "no quiet or scenic override").not.toMatch(/data-quiet-mode|data-scenic/);
      }
    }
  });

  it("stays still across every calm tier", () => {
    // Since DL-01 the motion tier is the one source: the draw is keyed to data-drawing,
    // which InstanceRings sets only in the Full tier, and the "none" tier zeroes the
    // duration token it uses. No per-attribute override repeats that.
    const animated: string[] = [];
    ast.walkDecls("animation", (declaration) => {
      if (declaration.value.startsWith("vx-instance-rings-draw")) animated.push((declaration.parent as Rule).selector);
    });
    expect(animated.length).toBeGreaterThan(0);
    for (const selector of animated) expect(selector).toContain('[data-drawing="true"]');
    expect(css).not.toMatch(/\[data-(?:effects="lite"|reduced-motion="true"|reduced-transparency="true"|high-contrast="true"|motion-tier="none")\]\s*\.vx-instance-rings__arc\s*[,{]/);
    expect(css).toMatch(/vx-instance-rings-draw var\(--duration-[\w-]+\)/);
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\)[\s\S]*?\.vx-instance-rings__arc\s*\{\s*animation:\s*none/);
  });

  it("gives data and scale different inks in high contrast and forced colours", () => {
    const hcTrack = declarations(':where([data-high-contrast="true"]) .vx-instance-rings__track', "stroke");
    const hcArc = declarations(':where([data-high-contrast="true"]) .vx-instance-rings__arc', "stroke");
    expect(hcArc).toEqual(["var(--text-primary)"]);
    expect(hcTrack).toEqual(["var(--text-tertiary)"]);

    // Forced colours also sets data-high-contrast, so its rules must come after
    // the high-contrast ones at the same specificity (`:where()` adds none).
    let forced: Rule[] = [];
    ast.walkAtRules("media", (media) => {
      if (media.params.includes("forced-colors: active")) {
        forced = (media.nodes ?? []).filter((node): node is Rule => node.type === "rule");
      }
    });
    const forcedStroke = (selector: string) => forced
      .filter((rule) => rule.selector.trim() === selector)
      .flatMap((rule) => (rule.nodes ?? []).filter((node) => node.type === "decl" && node.prop === "stroke"))
      .map((node) => (node as { value: string }).value);
    expect(forcedStroke(".vx-instance-rings__arc")).toEqual(["CanvasText"]);
    expect(forcedStroke(".vx-instance-rings__track")).toEqual(["GrayText"]);
    const position = (selector: string) => css.indexOf(selector);
    expect(position("@media (forced-colors: active)")).toBeGreaterThan(position(':where([data-high-contrast="true"]) .vx-instance-rings__arc'));
  });
});
