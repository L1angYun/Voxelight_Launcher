// SPDX-License-Identifier: GPL-3.0-only
import { readFileSync } from "node:fs";
import { parse, type Rule } from "postcss";
import { describe, expect, it } from "vitest";
import {
  DEPRECATED_VARIANT_ALIASES,
  GLASS_LEVELS,
  LENS_FROST_BLUR_PX,
  SMALL_LENS_MAX_AREA_PX2,
  bar,
  lens,
  lensMaterial,
  menu,
  resolveGlassLevel,
  sheet,
} from "./levels";
import { lensMaterial as geometryLensMaterial } from "./geometry";
interface GlassLevelsGenerator {
  readGlassLevels(sourceText: string, filename?: string): unknown;
  checkGlassLevels(css: string, parsed: unknown): string[];
}
// @ts-ignore Plain Node ESM build script without declaration file.
import * as glassLevelsGenerator from "../../../scripts/generate-glass-levels.mjs";
const { checkGlassLevels, readGlassLevels } = glassLevelsGenerator as unknown as GlassLevelsGenerator;

describe("glass levels single source of truth", () => {
  it("keeps tint monotonic across lens < bar < menu < sheet in both dark and light themes", () => {
    const ordered = [lens, bar, menu, sheet];
    for (const theme of ["dark", "light"] as const) {
      for (let index = 1; index < ordered.length; index += 1) {
        const previous = ordered[index - 1];
        const current = ordered[index];
        expect(current.tint[theme][0], `${current.name} ${theme} base`).toBeGreaterThan(previous.tint[theme][0]);
        expect(current.tint[theme][1], `${current.name} ${theme} max`).toBeGreaterThan(previous.tint[theme][1]);
      }
    }
    expect(bar.tint.dark).toEqual([0.30, 0.55]);
    expect(bar.tint.light).toEqual([0.40, 0.62]);
    expect(lens.contrastCap).toBe(0.72);
    expect(bar.contrastCap).toBe(0.72);
    expect(SMALL_LENS_MAX_AREA_PX2).toBe(40000);
  });

  it("defines menu (E4) frosted defaults and deprecated variant aliases", () => {
    expect(menu.blur).toBe("var(--glass-blur-frosted)");
    expect(menu.shadow).toBe("var(--shadow-4)");
    expect(menu.radius).toBe("var(--radius-lg)");
    expect(menu.padding).toBe("var(--space-2)");
    expect(menu.edgeWidthPx).toBe(28);
    expect(menu.filterTier).toBe("single");

    expect(DEPRECATED_VARIANT_ALIASES).toEqual({
      control: "lens",
      nav: "lens",
      toast: "bar",
      dialog: "menu",
    });
    expect(resolveGlassLevel("dialog")).toBe(menu);
    expect(resolveGlassLevel("control")).toBe(lens);
    expect(resolveGlassLevel("nav")).toBe(lens);
    expect(resolveGlassLevel("toast")).toBe(bar);
    expect(resolveGlassLevel("sheet")).toBe(sheet);
  });

  it("matches the generated CSS block in glass.css with every levels.ts value", () => {
    const levelsSource = readFileSync("src/visual/glass/levels.ts", "utf8");
    const cssSource = readFileSync("src/visual/glass/glass.css", "utf8");
    const parsed = readGlassLevels(levelsSource, "levels.ts");
    expect(checkGlassLevels(cssSource, parsed)).toEqual([]);

    const root = parse(cssSource);
    const declarations = (selector: string) => {
      const result: Record<string, string> = {};
      root.walkRules((rule: Rule) => {
        if (!rule.selectors.some((item) => item.trim() === selector)) return;
        rule.walkDecls((decl) => {
          result[decl.prop] = decl.value;
        });
      });
      return result;
    };

    for (const [name, level] of Object.entries(GLASS_LEVELS)) {
      const darkDecls = declarations(`.vx-glass-surface--${name}`);
      expect(darkDecls["--vx-glass-radius"]).toBe(level.radius);
      expect(darkDecls["--vx-glass-tint"]).toBe(String(level.tint.dark[0]));
      expect(darkDecls["--vx-lens-blur"]).toBe(level.blur);
      expect(darkDecls["--vx-lens-shadow"]).toBe(level.shadow);
      expect(darkDecls["--vx-lens-edge-width"]).toBe(`${level.edgeWidthPx}px`);
      expect(darkDecls["--vx-lens-dispersion"]).toBe(String(level.dispersion));
      expect(darkDecls["border-radius"]).toBe(level.radius);
      if (level.padding) expect(darkDecls.padding).toBe(level.padding);

      const lightDecls = declarations(`[data-theme="light"] .vx-glass-surface--${name}`);
      expect(lightDecls["--vx-glass-tint"]).toBe(String(level.tint.light[0]));
    }
  });

  it("writes the lens material knobs once, from lensMaterial", () => {
    const cssSource = readFileSync("src/visual/glass/glass.css", "utf8");
    const root = parse(cssSource);
    const knobs: Record<string, string[]> = {};
    root.walkDecls(/^--vx-lens-(?:refraction|frost|dispersion)$/, (decl) => {
      const rule = decl.parent as Rule;
      if (!rule.selectors?.some((selector) => selector.trim() === ":root")) return;
      (knobs[decl.prop] ??= []).push(decl.value);
    });
    expect(knobs).toEqual({
      "--vx-lens-refraction": [String(lensMaterial.refraction)],
      "--vx-lens-frost": [String(lensMaterial.frost)],
      "--vx-lens-dispersion": [String(lensMaterial.dispersion)],
    });
    expect(geometryLensMaterial).toBe(lensMaterial);
    expect(lens.blur).toBe(`calc(var(--vx-lens-frost) * ${LENS_FROST_BLUR_PX}px)`);
  });
});
