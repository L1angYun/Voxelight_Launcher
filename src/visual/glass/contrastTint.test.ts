import { describe, expect, it } from "vitest";
import { bar, lens, menu } from "./levels";
import { LENS_BUSY_BLUR_PX, solveSurfaceTint } from "./contrastTint";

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
});
