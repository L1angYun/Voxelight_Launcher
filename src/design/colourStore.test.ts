import { beforeEach, describe, expect, it, vi } from "vitest";
import { buildAccentScale, DEFAULT_ACCENT } from "./accent";
import { deriveAmbientPalette, deriveReadingPalette } from "./ambient";
import { deltaEOk, toOklch } from "./color";
import {
  COLOUR_BLEND_MS,
  getColourSample,
  getColourSnapshot,
  publishColourState,
  resetColourStoreForTests,
  setAmbientBackdrop,
  subscribeColourState,
} from "./colourStore";

const ZHULV = "#1ba784";
const ZHUHONG = "#ed5126";

function publish(accent: string, theme: "dark" | "light", now: number, extra: { ambientBackdrop?: string | null; forcedColors?: boolean } = {}) {
  publishColourState({
    scale: buildAccentScale(accent, theme),
    ambientPalette: deriveAmbientPalette(accent, theme),
    theme,
    now,
    ...extra,
  });
}

describe("colourStore", () => {
  beforeEach(() => {
    resetColourStoreForTests();
  });

  it("starts unpublished on the Windows blue so a standalone layer has a fallback", () => {
    const snapshot = getColourSnapshot();
    expect(snapshot.published).toBe(false);
    expect(snapshot.theme).toBe("dark");
    expect(snapshot.scale).toEqual(buildAccentScale(DEFAULT_ACCENT, "dark"));
    expect(snapshot.ambientPalette).toEqual(deriveAmbientPalette(DEFAULT_ACCENT, "dark"));
  });

  it("publishes one snapshot and notifies subscribers", () => {
    const listener = vi.fn();
    const unsubscribe = subscribeColourState(listener);
    publish(ZHUHONG, "dark", 1000);
    const snapshot = getColourSnapshot();
    expect(snapshot.published).toBe(true);
    expect(snapshot.theme).toBe("dark");
    expect(snapshot.ambientPalette).toEqual(deriveAmbientPalette(ZHUHONG, "dark"));
    expect(snapshot.readingPalette).toEqual(deriveReadingPalette(snapshot.ambientPalette, "dark"));
    expect(listener).toHaveBeenCalledTimes(1);
    unsubscribe();
    publish(ZHULV, "dark", 2000);
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("mixes a same-theme recolour over 450 ms in OKLCH and snaps at the end", () => {
    publish(ZHUHONG, "dark", 1000);
    publish(ZHULV, "dark", 2000);
    expect(getColourSnapshot().blendStartedAt).toBe(2000);

    const start = getColourSample(2000);
    expect(start.mix).toBe(0);
    expect(start.ambientPalette).toEqual(deriveAmbientPalette(ZHUHONG, "dark"));

    const middle = getColourSample(2000 + COLOUR_BLEND_MS / 2);
    expect(middle.mix).toBeCloseTo(0.5, 3);
    const startColors = deriveAmbientPalette(ZHUHONG, "dark");
    const endColors = deriveAmbientPalette(ZHULV, "dark");
    middle.ambientPalette.forEach((color, index) => {
      expect(deltaEOk(color, startColors[index])).toBeGreaterThan(0);
      expect(deltaEOk(color, endColors[index])).toBeGreaterThan(0);
    });

    const settled = getColourSample(2000 + COLOUR_BLEND_MS + 1);
    expect(settled.mix).toBe(1);
    expect(settled.ambientPalette).toEqual(endColors);
  });

  it("never passes through grey between two presets (top band chroma stays ≥ 0.06)", () => {
    publish(ZHUHONG, "dark", 1000);
    publish(ZHULV, "dark", 2000);
    for (let step = 0; step <= 10; step++) {
      const sample = getColourSample(2000 + (COLOUR_BLEND_MS * step) / 10);
      expect(toOklch(sample.ambientPalette[0]).c, `step ${step}`).toBeGreaterThanOrEqual(0.06);
    }
  });

  it("snaps on a theme flip and on forced colours, resolving the system palette", () => {
    publish(ZHUHONG, "dark", 1000);
    publish(ZHULV, "light", 2000);
    expect(getColourSnapshot().blendStartedAt).toBe(0);
    expect(getColourSample(2100).mix).toBe(1);

    publish(ZHULV, "light", 3000, { forcedColors: true });
    const forced = getColourSample(3000);
    expect(forced.forcedColors).toBe(true);
    expect(forced.scale).toEqual({
      base: "Highlight",
      hover: "Highlight",
      active: "Highlight",
      foreground: "CanvasText",
      ink: "CanvasText",
      indicator: "Highlight",
    });
    expect(forced.ambientPalette).toEqual(["Canvas", "Canvas", "Canvas", "Canvas"]);
    expect(getColourSnapshot().blendStartedAt).toBe(0);

    publish(ZHULV, "light", 4000, { forcedColors: false });
    expect(getColourSample(4000).forcedColors).toBe(false);
    expect(getColourSample(4000).scale.base).toBe(buildAccentScale(ZHULV, "light").base);
  });

  it("normalises and deduplicates the measured ambient backdrop", () => {
    publish(ZHUHONG, "dark", 1000);
    const before = getColourSnapshot().revision;
    setAmbientBackdrop("#ABCDEF");
    expect(getColourSnapshot().ambientBackdrop).toBe("#abcdef");
    expect(getColourSnapshot().revision).toBe(before + 1);
    setAmbientBackdrop("#abcdef");
    expect(getColourSnapshot().revision).toBe(before + 1);
    setAmbientBackdrop(null);
    expect(getColourSnapshot().ambientBackdrop).toBeNull();
  });

  it("keeps the backdrop across a provider republish", () => {
    setAmbientBackdrop("#223344");
    publish(ZHUHONG, "dark", 1000, { ambientBackdrop: "#223344" });
    expect(getColourSnapshot().ambientBackdrop).toBe("#223344");
  });
});
