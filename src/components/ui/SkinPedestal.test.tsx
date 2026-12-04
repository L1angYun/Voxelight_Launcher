// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse } from "postcss";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { SkinPedestal } from "./SkinPedestal";

let container: HTMLDivElement;
let root: Root;

describe("SkinPedestal", () => {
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

  it("renders a rotationally symmetric 40-dot lattice pedestal with glow, ring, and dial", async () => {
    await act(async () => {
      root.render(createElement(SkinPedestal, { className: "custom-pedestal" }));
    });

    const pedestal = container.querySelector<HTMLElement>(".vx-skin-pedestal")!;
    expect(pedestal).not.toBeNull();
    expect(pedestal.classList.contains("custom-pedestal")).toBe(true);
    expect(pedestal.getAttribute("aria-hidden")).toBe("true");
    expect(pedestal.dataset.lighting).toBe("celadon");
    expect(pedestal.dataset.rotating).toBe("false");

    const svg = pedestal.querySelector<SVGSVGElement>("svg.vx-skin-pedestal__svg")!;
    expect(svg).not.toBeNull();
    expect(svg.getAttribute("viewBox")).toBe("0 0 220 84");
    expect(svg.getAttribute("aria-hidden")).toBe("true");
    expect(svg.getAttribute("focusable")).toBe("false");

    const gradient = svg.querySelector("defs radialGradient");
    expect(gradient).not.toBeNull();
    const gradientId = gradient?.getAttribute("id");
    expect(gradientId).toBeTruthy();

    const glow = svg.querySelector("ellipse.vx-skin-pedestal__glow")!;
    expect(glow).not.toBeNull();
    expect(glow.getAttribute("fill")).toBe(`url(#${gradientId})`);

    const ring = svg.querySelector("ellipse.vx-skin-pedestal__ring")!;
    expect(ring).not.toBeNull();
    expect(ring.getAttribute("cx")).toBe("110");
    expect(ring.getAttribute("cy")).toBe("42");

    const dial = svg.querySelector("ellipse.vx-skin-pedestal__dial")!;
    expect(dial).not.toBeNull();
    expect(dial.getAttribute("pathLength")).toBe("360");
    expect(dial.getAttribute("stroke-dasharray")).toBe("3 12");

    const innerRing = svg.querySelector("ellipse.vx-skin-pedestal__inner-ring")!;
    expect(innerRing).not.toBeNull();

    const dotsGroup = svg.querySelector("g.vx-skin-pedestal__dots")!;
    expect(dotsGroup.getAttribute("shape-rendering")).toBe("crispEdges");
    const dots = dotsGroup.querySelectorAll("rect");
    expect(dots).toHaveLength(40);
    for (const dot of dots) {
      expect(dot.getAttribute("width")).toBe("2");
      expect(dot.getAttribute("height")).toBe("2");
    }
  });

  it("reflects lighting presets and rotating state", async () => {
    for (const lighting of ["celadon", "glaze", "hearth"] as const) {
      await act(async () => {
        root.render(createElement(SkinPedestal, { lighting, rotating: lighting !== "hearth" }));
      });
      const pedestal = container.querySelector<HTMLElement>(".vx-skin-pedestal")!;
      expect(pedestal.dataset.lighting).toBe(lighting);
      expect(pedestal.dataset.rotating).toBe(lighting !== "hearth" ? "true" : "false");
    }
  });

  it("stops rotation under lite/reduced-motion and reduces to a 1px ring in high contrast and forced colors", () => {
    const css = readFileSync("src/components/ui/skin-pedestal.css", "utf8");
    expect(css).not.toContain('data-motion="static"');

    const sheet = parse(css, { from: "skin-pedestal.css" });
    const layers = new Set<string>();
    sheet.walkAtRules("layer", (atRule) => {
      layers.add(atRule.params.trim());
    });
    expect([...layers].sort()).toEqual(["overrides", "primitives"]);

    const collectDecls = (predicate: (selector: string, inForcedColors: boolean) => boolean) => {
      const decls = new Map<string, string>();
      sheet.walkRules((rule) => {
        let inForcedColors = false;
        let inReducedMotionMedia = false;
        for (let p = rule.parent; p && p.type !== "root"; p = p.parent) {
          if (p.type === "atrule" && p.name === "media" && p.params.includes("forced-colors: active")) {
            inForcedColors = true;
          }
          if (p.type === "atrule" && p.name === "media" && p.params.includes("prefers-reduced-motion: reduce")) {
            inReducedMotionMedia = true;
          }
        }
        const effectiveSelector = inReducedMotionMedia
          ? `@media (prefers-reduced-motion: reduce) ${rule.selector}`
          : rule.selector;
        if (!predicate(effectiveSelector, inForcedColors)) return;
        rule.walkDecls((decl) => {
          decls.set(decl.prop, decl.value);
        });
      });
      return decls;
    };

    for (const state of ['[data-effects="lite"]', '[data-reduced-motion="true"]', '[data-reduced-transparency="true"]']) {
      const dial = collectDecls((sel, forced) => !forced && sel.split(",").some((s) => s.trim() === `${state} .vx-skin-pedestal__dial`));
      expect(dial.get("animation")).toBe("none");
    }
    const reducedMediaDial = collectDecls((sel) => sel === "@media (prefers-reduced-motion: reduce) .vx-skin-pedestal__dial");
    expect(reducedMediaDial.get("animation")).toBe("none");

    const hcHidden = collectDecls((sel, forced) => !forced && sel.split(",").some((s) => s.trim() === '[data-high-contrast="true"] .vx-skin-pedestal__glow'));
    expect(hcHidden.get("display")).toBe("none");
    const hcRing = collectDecls((sel, forced) => !forced && sel.split(",").some((s) => s.trim() === '[data-high-contrast="true"] .vx-skin-pedestal__ring'));
    expect(hcRing.get("stroke")).toBe("var(--text-primary)");
    expect(hcRing.get("opacity")).toBe("1");

    const forcedHidden = collectDecls((sel, forced) => forced && sel.split(",").some((s) => s.trim() === ".vx-skin-pedestal__glow"));
    expect(forcedHidden.get("display")).toBe("none");
    const forcedRing = collectDecls((sel, forced) => forced && sel.split(",").some((s) => s.trim() === ".vx-skin-pedestal__ring"));
    expect(forcedRing.get("stroke")).toBe("CanvasText");
    expect(forcedRing.get("opacity")).toBe("1");
  });
});
