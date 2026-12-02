// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { computeRimTint, syncSurfaceRimTint } from "./rimCoupling";

describe("rimCoupling", () => {
  it("blends ambient color softly toward white for dark and light themes", () => {
    expect(computeRimTint(null, "dark")).toBeNull();
    expect(computeRimTint("invalid", "dark")).toBeNull();

    const dark = computeRimTint("#0080ff", "dark");
    const light = computeRimTint("#0080ff", "light");
    expect(dark).toMatch(/^#[0-9a-f]{6}$/);
    expect(light).toMatch(/^#[0-9a-f]{6}$/);
    expect(dark).not.toBe("#ffffff");
    expect(light).not.toBe(dark);
  });

  it("writes --vx-lens-rim-tint only on svg.vx-lens-reflection without touching surface wrapper style", () => {
    const surface = document.createElement("div");
    surface.className = "vx-glass-surface";
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("class", "vx-lens-reflection");
    surface.appendChild(svg);

    syncSurfaceRimTint(surface, "#d4e8ff");
    expect(svg.style.getPropertyValue("--vx-lens-rim-tint")).toBe("#d4e8ff");
    expect(surface.getAttribute("style")).toBeNull();

    syncSurfaceRimTint(surface, null);
    expect(svg.style.getPropertyValue("--vx-lens-rim-tint")).toBe("");
    expect(surface.getAttribute("style")).toBeNull();
  });
});
