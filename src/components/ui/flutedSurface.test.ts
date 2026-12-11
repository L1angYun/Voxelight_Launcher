import { readFileSync } from "node:fs";
import { parse } from "postcss";
import { describe, expect, it } from "vitest";

const flutedCss = readFileSync("src/components/ui/fluted-surface.css", "utf8");

describe("fluted-surface.css", () => {
  it("defines .vx-fluted-band inside @layer primitives and omits .vx-fluted-accent", () => {
    const root = parse(flutedCss, { from: "src/components/ui/fluted-surface.css" });
    const layers: string[] = [];
    let bandRuleFound = false;

    root.walkAtRules("layer", (atRule) => {
      layers.push(atRule.params.trim());
    });

    expect(layers).toEqual(["primitives", "overrides"]);
    expect(flutedCss).not.toContain(".vx-fluted-accent");
    expect(flutedCss).not.toContain("backdrop-filter");
    expect(flutedCss).not.toContain('data-motion="static"');

    root.walkRules((rule) => {
      if (rule.selector.trim() === ".vx-fluted-band" && rule.parent?.type === "atrule" && rule.parent.name === "layer" && rule.parent.params.trim() === "primitives") {
        bandRuleFound = true;
        const decls = new Map<string, string>();
        rule.walkDecls((decl) => { decls.set(decl.prop, decl.value); });
        expect(decls.get("border")).toBe("0");
        expect(decls.get("background-image")).toContain("var(--lattice-pitch-fine-snap)");
        expect(decls.get("mask-image")).toContain("linear-gradient");
        expect(decls.get("-webkit-mask-image")).toContain("linear-gradient");
      }
    });

    expect(bandRuleFound).toBe(true);
  });

  it("degrades to a static gradient in lite mode and hides under high-contrast, reduced-transparency, and forced-colors", () => {
    const root = parse(flutedCss, { from: "src/components/ui/fluted-surface.css" });
    const hiddenSelectors = new Set<string>();
    let liteMaskNone = false;
    let liteStaticGradient = false;
    let forcedColorsHidden = false;

    root.walkRules((rule) => {
      const parent = rule.parent;
      const inOverrides =
        (parent?.type === "atrule" && parent.name === "layer" && parent.params.trim() === "overrides")
        || (parent?.type === "atrule" && parent.name === "media" && parent.parent?.type === "atrule" && parent.parent.name === "layer" && parent.parent.params.trim() === "overrides");
      if (!inOverrides) return;

      const decls = new Map<string, string>();
      rule.walkDecls((decl) => { decls.set(decl.prop, decl.value); });

      if (rule.selector.trim() === '[data-effects="lite"] .vx-fluted-band') {
        liteMaskNone = decls.get("mask-image") === "none" && decls.get("-webkit-mask-image") === "none";
        const bg = decls.get("background-image") ?? "";
        liteStaticGradient = bg.includes("linear-gradient(") && !bg.includes("repeating-linear-gradient");
      }

      if (decls.get("display") === "none") {
        for (const selector of rule.selectors) {
          hiddenSelectors.add(selector.trim());
        }
        if (parent?.type === "atrule" && parent.name === "media" && parent.params.includes("forced-colors: active")) {
          forcedColorsHidden = rule.selectors.some((selector) => selector.trim() === ".vx-fluted-band");
        }
      }
    });

    expect(liteMaskNone).toBe(true);
    expect(liteStaticGradient).toBe(true);
    expect(hiddenSelectors.has('[data-high-contrast="true"] .vx-fluted-band')).toBe(true);
    expect(hiddenSelectors.has('[data-reduced-transparency="true"] .vx-fluted-band')).toBe(true);
    expect(forcedColorsHidden).toBe(true);
  });
});
