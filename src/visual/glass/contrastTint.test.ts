import { describe, expect, it, vi } from "vitest";
import { bar, lens, menu, sheet } from "./levels";
import { LENS_BUSY_BLUR_PX, solveSurfaceTint } from "./contrastTint";
import { contrast } from "../../design/accent";

const rect = { x: 24, y: 16, width: 200, height: 48 };

describe("G8 contrast-solved glass tint", () => {
  it("returns variant base alpha on calm backdrops", () => {
    const darkCalm = solveSurfaceTint({
      level: lens,
      theme: "dark",
      rect,
      provider: () => ({ minLuminance: 0.01, maxLuminance: 0.03, calm: true }),
    });
    expect(darkCalm.alpha).toBe(lens.tint.dark[0]);
    expect(darkCalm.blurOverride).toBeNull();
    expect(darkCalm.usedProvider).toBe(true);

    const lightCalm = solveSurfaceTint({
      level: bar,
      theme: "light",
      rect,
      provider: () => ({ minLuminance: 0.88, maxLuminance: 0.96, calm: true }),
    });
    expect(lightCalm.alpha).toBe(bar.tint.light[0]);
    expect(lightCalm.blurOverride).toBeNull();
  });

  it("raises alpha up to 0.72 cap on harsh backgrounds and triggers 3px lens blur above 0.45", () => {
    const harshBrightInDark = solveSurfaceTint({
      level: lens,
      theme: "dark",
      rect,
      provider: () => ({ minLuminance: 0.85, maxLuminance: 1.0, worstLightHex: "#ffffff", calm: false }),
    });
    expect(harshBrightInDark.alpha).toBeGreaterThan(0.45);
    expect(harshBrightInDark.alpha).toBeLessThanOrEqual(0.72);
    expect(harshBrightInDark.blurOverride).toBe(LENS_BUSY_BLUR_PX);

    const harshDarkInLight = solveSurfaceTint({
      level: bar,
      theme: "light",
      rect,
      provider: () => ({ minLuminance: 0.0, maxLuminance: 0.05, worstDarkHex: "#000000", calm: false }),
    });
    expect(harshDarkInLight.alpha).toBeGreaterThan(bar.tint.light[0]);
    expect(harshDarkInLight.alpha).toBeLessThanOrEqual(0.72);
    // Bar keeps its own frosted blur; only lens weakens lattice peek-through with 3px blur.
    expect(harshDarkInLight.blurOverride).toBeNull();
  });

  it("applies 3px blur on lens when customBackgroundActive is set even if alpha is mild", () => {
    const customBg = solveSurfaceTint({
      level: lens,
      theme: "dark",
      rect,
      customBackgroundActive: true,
      provider: () => ({ minLuminance: 0.02, maxLuminance: 0.05, customBackgroundActive: true, calm: false }),
    });
    expect(customBg.blurOverride).toBe(LENS_BUSY_BLUR_PX);

    const menuResult = solveSurfaceTint({
      level: menu,
      theme: "dark",
      rect,
      customBackgroundActive: true,
      provider: () => ({ minLuminance: 0.9, maxLuminance: 1.0, customBackgroundActive: true, calm: false }),
    });
    expect(menuResult.alpha).toBeLessThanOrEqual(menu.contrastCap);
    expect(menuResult.blurOverride).toBeNull();
  });

  it("holds the contrast floor on the painted tint when the material scales it", () => {
    const bright = () => ({ minLuminance: 0.6, maxLuminance: 0.62, worstLightHex: "#cfcfcf", calm: false });
    const full = solveSurfaceTint({ level: bar, theme: "dark", rect, provider: bright });
    const light = solveSurfaceTint({ level: bar, theme: "dark", rect, provider: bright, tintScale: 0.72 });
    // The bar paints the written value × 0.72, which must equal what the full material needs.
    expect(full.alpha).toBeGreaterThan(bar.tint.dark[0]);
    expect(light.alpha * 0.72).toBeCloseTo(full.alpha, 3);

    // Calm backdrops keep the material's lighter look: written base, painted base × scale.
    const calm = solveSurfaceTint({
      level: bar, theme: "dark", rect, tintScale: 0.72,
      provider: () => ({ minLuminance: 0.005, maxLuminance: 0.02, calm: false }),
    });
    expect(calm.alpha).toBeCloseTo(bar.tint.dark[0], 6);

    // The cap is a painted limit too.
    const white = solveSurfaceTint({
      level: bar, theme: "dark", rect, tintScale: 0.72,
      provider: () => ({ minLuminance: 1, maxLuminance: 1, worstLightHex: "#ffffff", calm: false }),
    });
    expect(white.alpha * 0.72).toBeCloseTo(bar.contrastCap, 6);
  });

  it("holds the contrast floor on the colour the browser paints over a photo", () => {
    // Browsers lay a translucent layer over its backdrop in plain sRGB.
    const painted = (backdrop: string, tint: string, alpha: number) => `#${[1, 3, 5].map((at) => {
      const [under, over] = [backdrop, tint].map((hex) => Number.parseInt(hex.slice(at, at + 2), 16));
      return Math.round(under + (over - under) * alpha).toString(16).padStart(2, "0");
    }).join("")}`;
    const cases = [
      // Menus and sheets paint --surface-overlay, the bar paints --surface-panel.
      { level: menu, theme: "dark", tint: "#22252b", text: "#b6b4b0", backdrops: ["#ffffff", "#c1c1c2", "#838485"] },
      { level: sheet, theme: "dark", tint: "#22252b", text: "#b6b4b0", backdrops: ["#ffffff", "#c1c1c2", "#838485"] },
      { level: bar, theme: "dark", tint: "#0e1013", text: "#b6b4b0", backdrops: ["#a0a0a1", "#6d6e6f"] },
      { level: menu, theme: "light", tint: "#ffffff", text: "#484c52", backdrops: ["#000000", "#404040"] },
    ] as const;
    for (const { level, theme, tint, text, backdrops } of cases) for (const backdrop of backdrops) {
      const { alpha } = solveSurfaceTint({
        level, theme, rect, customBackgroundActive: true,
        provider: () => ({ minLuminance: 0, maxLuminance: 1, worstDarkHex: backdrop, worstLightHex: backdrop, calm: false }),
      });
      expect(contrast(text, painted(backdrop, tint, alpha)), `${level.name} ${theme} over ${backdrop}`).toBeGreaterThanOrEqual(4.45);
    }
  });

  it("falls back cleanly to fixed tint ranges when DL-03 provider is absent", () => {
    const fallback = solveSurfaceTint({
      level: lens,
      theme: "dark",
      rect,
      provider: null,
    });
    expect(fallback.usedProvider).toBe(false);
    expect(fallback.alpha).toBeGreaterThanOrEqual(lens.tint.dark[0]);
    expect(fallback.alpha).toBeLessThanOrEqual(lens.tint.dark[1]);
  });

  it("starts menus denser only while MENU_TINT is dense", () => {
    const calm = () => ({ minLuminance: 0.01, maxLuminance: 0.03, calm: true });
    const solve = () => solveSurfaceTint({ level: menu, theme: "dark", rect, provider: calm, customBackgroundActive: false }).alpha;
    const lensAlpha = () => solveSurfaceTint({ level: lens, theme: "dark", rect, provider: calm, customBackgroundActive: false }).alpha;
    const dataset: DOMStringMap = {};
    vi.stubGlobal("document", { documentElement: { dataset } });
    try {
      expect(solve()).toBe(menu.tint.dark[0]);
      dataset.menuTint = "dense";
      expect(solve()).toBe(0.66);
      expect(lensAlpha()).toBe(lens.tint.dark[0]);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("starts light sheets denser over the ink scrim, so the dim behind a dialog does not grey the dialog", () => {
    const calm = () => ({ minLuminance: 0.8, maxLuminance: 0.9, calm: true });
    const solve = (theme: "dark" | "light") =>
      solveSurfaceTint({ level: sheet, theme, rect, provider: calm, customBackgroundActive: false }).alpha;
    const dataset: DOMStringMap = {};
    vi.stubGlobal("document", { documentElement: { dataset } });
    try {
      expect(solve("light")).toBe(sheet.tint.light[0]);
      dataset.lightScrim = "ink";
      expect(solve("light")).toBe(0.68);
      expect(solve("dark")).toBe(sheet.tint.dark[0]);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
