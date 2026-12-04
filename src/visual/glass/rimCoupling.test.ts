// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { toOklch as hexToOklch } from "../../design/color";
import {
  computeLightHighlightTint,
  computeRimTint,
  sampleAmbientFieldSamples,
  syncSurfaceRimTint,
} from "./rimCoupling";

describe("OKLCH rimCoupling", () => {
  it("computes OKLCH rim tint with dark L=0.93, light L=0.97 and C <= min(0.05, 0.5*fieldC)", () => {
    expect(computeRimTint(null, "dark")).toBeNull();
    expect(computeRimTint("invalid", "dark")).toBeNull();

    const ambient = "#e65082";
    const fieldC = hexToOklch(ambient).c;
    const darkHex = computeRimTint(ambient, "dark")!;
    const lightHex = computeRimTint(ambient, "light")!;
    expect(darkHex).toMatch(/^#[0-9a-f]{6}$/);
    expect(lightHex).toMatch(/^#[0-9a-f]{6}$/);

    const darkOklch = hexToOklch(darkHex);
    const lightOklch = hexToOklch(lightHex);
    expect(darkOklch.l).toBeCloseTo(0.93, 1);
    expect(lightOklch.l).toBeCloseTo(0.97, 1);
    expect(darkOklch.c).toBeLessThanOrEqual(Math.min(0.05, 0.5 * fieldC) + 0.005);
    expect(lightOklch.c).toBeLessThanOrEqual(0.055);
  });

  it("computes circular-weighted hue from multiple ambient field samples and strong light highlight", () => {
    const tint = computeRimTint(
      [
        { color: "#f1a2a4", weight: 0.8 },
        { color: "#8fc5d4", weight: 0.2 },
      ],
      "light",
    );
    expect(tint).toMatch(/^#[0-9a-f]{6}$/);

    const pinkHighlight = computeLightHighlightTint("#f1a2a4")!;
    const celadonHighlight = computeLightHighlightTint("#8bd0e5")!;
    expect(hexToOklch(pinkHighlight).l).toBeCloseTo(0.72, 1);
    expect(hexToOklch(pinkHighlight).c).toBeGreaterThanOrEqual(0.08);
    expect(hexToOklch(celadonHighlight).l).toBeCloseTo(0.72, 1);
    expect(hexToOklch(celadonHighlight).c).toBeGreaterThanOrEqual(0.06);
  });

  it("writes --vx-lens-rim-tint and --vx-lens-light-highlight only on svg.vx-lens-reflection", () => {
    const surface = document.createElement("div");
    surface.className = "vx-glass-surface";
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("class", "vx-lens-reflection");
    surface.appendChild(svg);

    syncSurfaceRimTint(surface, "#d4e8ff", "#5fb0ff");
    expect(svg.style.getPropertyValue("--vx-lens-rim-tint")).toBe("#d4e8ff");
    expect(svg.style.getPropertyValue("--vx-lens-light-highlight")).toBe("#5fb0ff");
    expect(surface.getAttribute("style")).toBeNull();

    syncSurfaceRimTint(surface, null, null);
    expect(svg.style.getPropertyValue("--vx-lens-rim-tint")).toBe("");
    expect(svg.style.getPropertyValue("--vx-lens-light-highlight")).toBe("");
    expect(surface.getAttribute("style")).toBeNull();
  });

  it("samples 4 spatial ambient fields in canvas mode without collapsing chroma to grey", () => {
    const ambient = document.createElement("div");
    ambient.className = "vx-ambient";
    ambient.dataset.ambientMode = "canvas";
    ambient.style.setProperty("--ambient-color-0", "rgba(0, 0, 0, 0)");
    document.body.appendChild(ambient);
    document.documentElement.dataset.accentSource = "custom";
    document.documentElement.style.setProperty("--accent", "#d2357d");
    try {
      const samples = sampleAmbientFieldSamples({ x: 320, y: 760, width: 48, height: 48 }, "light");
      expect(Array.isArray(samples)).toBe(true);
      expect(samples).toHaveLength(4);
      const highlight = computeLightHighlightTint(samples)!;
      expect(hexToOklch(highlight).c).toBeGreaterThanOrEqual(0.05);
    } finally {
      ambient.remove();
      delete document.documentElement.dataset.accentSource;
      document.documentElement.style.removeProperty("--accent");
    }
  });
});
