// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { cssDurationMs, glassHoleMask, insetHole, insideBackdropRoot } from "./glassHoles";

describe("container glass holes", () => {
  it("cuts nothing without an open hole", () => {
    expect(glassHoleMask([])).toBeNull();
    expect(glassHoleMask([{ x: 0, y: 0, width: 40, height: 20, open: 0 }])).toBeNull();
  });

  it("subtracts a pill made of a middle and two caps that never overlap", () => {
    const mask = glassHoleMask([{ x: 10, y: 4, width: 100, height: 40 }])!;
    expect(mask.composite).toBe("subtract, add, add, add");
    expect(mask.position.split(", ")).toEqual(["0 0", "30px 4px", "10px 4px", "90px 4px"]);
    expect(mask.size.split(", ")).toEqual(["100% 100%", "60px 40px", "20px 40px", "20px 40px"]);
    expect(mask.image).toContain("radial-gradient(circle 20px at 100% 50%");
    expect(mask.image).toContain("radial-gradient(circle 20px at 0% 50%");
  });

  it("makes a circle of two caps and a partly open hole translucent", () => {
    const mask = glassHoleMask([{ x: 0, y: 0, width: 30, height: 30, open: 0.4 }])!;
    expect(mask.composite).toBe("subtract, add, add");
    expect(mask.image).toContain("rgb(0 0 0 / 0.4)");
  });

  it("keeps the hole under the control's own rim", () => {
    expect(insetHole({ x: 10, y: 10, width: 40, height: 20 }, 1)).toEqual({ x: 11, y: 11, width: 38, height: 18 });
  });

  it("notices an ancestor that cuts what the glass can sample", () => {
    const outer = document.createElement("div");
    const inner = document.createElement("div");
    const glass = document.createElement("div");
    outer.append(inner);
    inner.append(glass);
    document.body.append(outer);
    expect(insideBackdropRoot(glass)).toBe(false);
    outer.style.opacity = "0.4";
    expect(insideBackdropRoot(glass)).toBe(true);
    outer.style.opacity = "1";
    inner.style.filter = "blur(2px)";
    expect(insideBackdropRoot(glass)).toBe(true);
    outer.remove();
  });

  it("reads a duration token in milliseconds", () => {
    const element = document.createElement("div");
    document.body.append(element);
    element.style.setProperty("--duration-slow", "0.24s");
    expect(cssDurationMs(element, "--duration-slow")).toBe(240);
    element.style.setProperty("--duration-slow", "180ms");
    expect(cssDurationMs(element, "--duration-slow")).toBe(180);
    element.style.setProperty("--duration-slow", "0s");
    expect(cssDurationMs(element, "--duration-slow")).toBe(0);
    expect(cssDurationMs(element, "--missing")).toBe(0);
    element.remove();
  });
});
