// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse, type Rule } from "postcss";
import { act, createElement, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { createLauncherI18n } from "../../i18n";
import { derivePlayWeeks, PlayWeeks } from "./PlayWeeks";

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

const summary = "Played 3 h 45 min in the last 8 weeks";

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

async function render(props: ComponentProps<typeof PlayWeeks>) {
  await act(async () => {
    root.render(createElement(I18nextProvider, { i18n }, createElement(PlayWeeks, props)));
  });
}

const chart = () => container.querySelector<HTMLElement>(".vx-play-weeks");
const weeks = () => [...container.querySelectorAll<HTMLElement>(".vx-play-weeks__week")];
const fills = () => [...container.querySelectorAll<HTMLElement>(".vx-play-weeks__fill")];

async function finishRise(fill: HTMLElement, animationName = "vx-play-weeks-rise") {
  await act(async () => {
    for (const type of ["animationend", "webkitAnimationEnd"]) {
      const event = new Event(type, { bubbles: true });
      Object.defineProperty(event, "animationName", { value: animationName });
      fill.dispatchEvent(event);
    }
  });
}

describe("PlayWeeks", () => {
  it("stands one column per week side by side, this week last", async () => {
    await render({ playDays, now: NOW });

    expect(chart()).not.toBeNull();
    expect(container.querySelector("canvas, svg")).toBeNull();
    expect(weeks()).toHaveLength(8);
    // Only weeks 0, 3, 5, 6 and 7 hold real entries; the rest keep an empty column.
    expect(weeks().map((week) => week.childElementCount)).toEqual([1, 0, 0, 1, 0, 1, 1, 1]);
    expect(fills().map((fill) => fill.style.getPropertyValue("--vx-week-share"))).toEqual(["10%", "12.5%", "25%", "50%", "100%"]);
    expect(weeks().map((week) => week.dataset.current)).toEqual([...Array(7).fill(undefined), "true"]);
  });

  it("names the graphic once, with a hover tooltip, and adds no text to the value", async () => {
    await render({ playDays, now: NOW });
    expect(chart()!.getAttribute("role")).toBe("img");
    // The summary is the name; the tooltip adds how to read the columns.
    expect(chart()!.getAttribute("aria-label")).toBe(summary);
    expect(chart()!.getAttribute("title")).toBe(`${summary}\nEach column is seven days, the last one ends today; a taller column means more play.`);
    // Nothing leaks into the surrounding <dd> text.
    expect(container.textContent).toBe("");
  });

  it("reads out each week where the total already stands beside it", async () => {
    await render({ playDays, now: NOW, byWeek: true });
    expect(chart()!.getAttribute("aria-label")).toBe("By week, oldest first: 1 min, 0 min, 0 min, 15 min, 0 min, 30 min, 1 h 0 min, 2 h 0 min");
  });

  it("measures every week against the busiest one and keeps a short week visible", () => {
    const derived = derivePlayWeeks(playDays, NOW);
    expect(derived.recentSeconds).toBe(13_501);
    expect(derived.weeks.map((week) => week.seconds)).toEqual([1, 0, 0, 900, 0, 1800, 3600, 7200]);
    expect(derived.weeks.map((week) => week.share)).toEqual([10, 0, 0, 12.5, 0, 25, 50, 100]);
  });

  it("shows a single played week as one full column among empty ones", async () => {
    await render({ playDays: { [dayKey(0)]: 2040 }, now: NOW });
    expect(weeks()).toHaveLength(8);
    expect(fills()).toHaveLength(1);
    expect(weeks()[7].contains(fills()[0])).toBe(true);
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
      expect(chart(), JSON.stringify(value)).toBeNull();
    }
  });

  it("rises once in the Full tier and stands still after the last played week arrived", async () => {
    await render({ playDays, now: NOW });
    expect(chart()!.dataset.rising).toBe("true");

    // An earlier column or another animation does not end it.
    await finishRise(fills()[0]);
    await finishRise(fills().at(-1)!, "something-else");
    expect(chart()!.dataset.rising).toBe("true");

    await finishRise(fills().at(-1)!);
    expect(chart()!.dataset.rising).toBeUndefined();

    // Nothing later can restart it: re-rendering with the same or newer data stays still.
    await render({ playDays: { ...playDays, [dayKey(0)]: 7200 }, now: NOW });
    expect(chart()!.dataset.rising).toBeUndefined();
  });

  it("ends the rise on the last played week when this week is still empty", async () => {
    await render({ playDays: { [dayKey(30)]: 1200, [dayKey(16)]: 2400 }, now: NOW });
    expect(fills()).toHaveLength(2);
    expect(chart()!.dataset.rising).toBe("true");
    await finishRise(fills()[1]);
    expect(chart()!.dataset.rising).toBeUndefined();
  });

  it("never rises in Lite, and leaving the Full tier ends a rise for good", async () => {
    mockAppearance = { effects: "lite", reducedMotion: false, reducedTransparency: false, highContrast: false };
    await render({ playDays, now: NOW });
    expect(chart()!.dataset.rising).toBeUndefined();

    await act(async () => root.unmount());
    root = createRoot(container);
    mockAppearance = { effects: "full", reducedMotion: false, reducedTransparency: false, highContrast: false };
    await render({ playDays, now: NOW });
    expect(chart()!.dataset.rising).toBe("true");

    mockAppearance = { effects: "full", reducedMotion: true, reducedTransparency: false, highContrast: false };
    await render({ playDays, now: NOW });
    expect(chart()!.dataset.rising).toBeUndefined();

    mockAppearance = { effects: "full", reducedMotion: false, reducedTransparency: false, highContrast: false };
    await render({ playDays, now: NOW });
    expect(chart()!.dataset.rising).toBeUndefined();
  });

  it("does not start the rise inside a quiet or scenic window", async () => {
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
      expect(chart()!.dataset.rising, name).toBeUndefined();
      await act(async () => root.unmount());
      body.remove();
      container = document.createElement("div");
      document.body.append(container);
      root = createRoot(container);
    }
  });
});

describe("play weeks styles", () => {
  const css = readFileSync("src/components/ui/play-weeks.css", "utf8");
  const ast = parse(css, { from: "play-weeks.css" });
  const rules: Rule[] = [];
  ast.walkRules((rule) => { rules.push(rule); });
  const declarations = (selector: string, prop: string, from: Rule[] = rules) => from
    .filter((rule) => rule.selectors.map((item) => item.trim()).includes(selector))
    .flatMap((rule) => (rule.nodes ?? []).filter((node) => node.type === "decl" && node.prop === prop))
    .map((node) => (node as { value: string }).value);

  it("uses only the declared cascade layers and no raw sizes", () => {
    const layers = new Set<string>();
    ast.walkAtRules("layer", (rule) => {
      layers.add(rule.params.trim());
    });
    expect([...layers].sort()).toEqual(["overrides", "primitives"]);
    expect(css).not.toMatch(/(?:padding|margin|gap|inline-size|block-size):\s*\d+px/);
  });

  it("draws solid columns, never dots, dashes or a texture", () => {
    expect(css).not.toMatch(/dash|lattice|repeating|radial-gradient/);
    expect(declarations(".vx-play-weeks__week", "background")[0]).toBe("var(--fill-selected)");
    expect(declarations(".vx-play-weeks__fill", "background")[0]).toBe("var(--accent-indicator)");
  });

  it("moves only while React marks the single rise, and only by transform", () => {
    const rise = '.vx-play-weeks[data-rising="true"] .vx-play-weeks__fill';
    expect(declarations(rise, "animation")[0]).toMatch(/^vx-play-weeks-rise var\(--duration-spring-enter\) var\(--ease-[\w-]+\) backwards$/);
    const animated: string[] = [];
    ast.walkDecls("animation", (declaration) => {
      if (declaration.value.startsWith("vx-play-weeks-rise")) animated.push((declaration.parent as Rule).selector);
    });
    expect(animated).toEqual([rise]);
    ast.walkAtRules("keyframes", (frames) => {
      frames.walkDecls((declaration) => { expect(declaration.prop).toBe("transform"); });
    });
    // A quiet-mode or scenic toggle must not touch `animation`: removing such an
    // override would restart the rise on every refocus.
    expect(css).not.toMatch(/data-quiet-mode|data-scenic/);
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\)[\s\S]*?animation:\s*none/);
  });

  it("gives data and scale different inks in high contrast and forced colours", () => {
    expect(declarations(':where([data-high-contrast="true"]) .vx-play-weeks__fill', "background")).toEqual(["var(--text-primary)"]);
    // Forced colours also sets data-high-contrast, so its rules must come after the
    // high-contrast ones at the same specificity (`:where()` adds none).
    let forced: Rule[] = [];
    ast.walkAtRules("media", (media) => {
      if (media.params.includes("forced-colors: active")) {
        forced = (media.nodes ?? []).filter((node): node is Rule => node.type === "rule");
      }
    });
    expect(declarations(".vx-play-weeks__fill", "background", forced)).toEqual(["CanvasText"]);
    expect(declarations(".vx-play-weeks__week", "background", forced)).toEqual(["Canvas"]);
    expect(css.indexOf("@media (forced-colors: active)")).toBeGreaterThan(css.indexOf(':where([data-high-contrast="true"]) .vx-play-weeks__fill'));
  });
});
