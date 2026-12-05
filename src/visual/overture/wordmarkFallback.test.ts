// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { buildWordmarkPalette, WORDMARK_CELL_COUNT } from "../../components/world/wordmarkPainter";
import { createWordmarkFallback, type WordmarkFallbackPhase } from "./wordmarkFallback";

const palette = buildWordmarkPalette({
  light: false,
  ink: { r: 239, g: 237, b: 233, a: 1 },
  warm: { r: 197, g: 166, b: 139, a: 1 },
  cold: { r: 168, g: 175, b: 206, a: 1 },
  terrain: { r: 236, g: 231, b: 218, a: 0.12 },
});

afterEach(() => {
  vi.useRealTimers();
  document.body.replaceChildren();
});

describe("calm-tier wordmark fallback", () => {
  it("renders one static lit Doto cell for every wordmark cell, then fades and removes itself", () => {
    vi.useFakeTimers();
    const host = document.createElement("div");
    document.body.append(host);
    const phases: WordmarkFallbackPhase[] = [];
    const committed = vi.fn();
    const fallback = createWordmarkFallback(host, 1440, 930, {
      highContrast: false,
      palette,
      holdMs: 900,
      fadeMs: 240,
      onPhase: phase => phases.push(phase),
      onCommitted: committed,
    });
    fallback.start();
    const dots = host.querySelectorAll(".vx-wordmark-fallback__dot");
    expect(dots).toHaveLength(WORDMARK_CELL_COUNT);
    expect(host.querySelector(".vx-wordmark-fallback")?.getAttribute("data-phase")).toBe("static");
    expect(host.querySelector(".vx-wordmark-fallback")?.getAttribute("data-tone")).toBe("lit");
    expect([...dots].every(dot => dot.getAttribute("data-tone") === "lit")).toBe(true);

    vi.advanceTimersByTime(0);
    expect(committed).toHaveBeenCalledOnce();

    vi.advanceTimersByTime(900);
    expect(host.querySelector(".vx-wordmark-fallback")?.getAttribute("data-leaving")).toBe("true");
    expect(phases).toContain("leaving");

    vi.advanceTimersByTime(240);
    expect(host.querySelector(".vx-wordmark-fallback")).toBeNull();
    expect(phases.at(-1)).toBe("done");
  });

  it("skips on input without waiting for the hold", () => {
    vi.useFakeTimers();
    const host = document.createElement("div");
    document.body.append(host);
    const phases: WordmarkFallbackPhase[] = [];
    const fallback = createWordmarkFallback(host, 1440, 930, {
      highContrast: false,
      palette,
      holdMs: 900,
      fadeMs: 240,
      onPhase: phase => phases.push(phase),
    });
    fallback.start();
    fallback.skip();
    expect(host.querySelector(".vx-wordmark-fallback")?.getAttribute("data-leaving")).toBe("true");
    expect(phases).toContain("leaving");
    vi.advanceTimersByTime(240);
    expect(host.querySelector(".vx-wordmark-fallback")).toBeNull();
    expect(phases.at(-1)).toBe("done");
  });

  it("uses the text colour only in high contrast, with no sweep or fall", () => {
    const host = document.createElement("div");
    document.body.append(host);
    const fallback = createWordmarkFallback(host, 1050, 720, {
      highContrast: true,
      palette,
      holdMs: 10_000,
    });
    fallback.start();
    const dots = host.querySelectorAll(".vx-wordmark-fallback__dot");
    expect(dots).toHaveLength(WORDMARK_CELL_COUNT);
    expect([...dots].every(dot => dot.getAttribute("data-tone") === "text")).toBe(true);
    expect([...dots].every(dot => (dot as HTMLElement).style.backgroundColor.includes("239"))).toBe(true);
    expect(host.querySelector(".vx-wordmark-fallback")?.getAttribute("data-lit")).toBe(String(WORDMARK_CELL_COUNT));
    fallback.dispose();
    expect(host.querySelector(".vx-wordmark-fallback")).toBeNull();
  });

  it("keeps the same cell count and Doto rows when the host resizes", () => {
    const host = document.createElement("div");
    document.body.append(host);
    const fallback = createWordmarkFallback(host, 1440, 930, {
      highContrast: false,
      palette,
      holdMs: 10_000,
    });
    const firstLeft = (host.querySelector(".vx-wordmark-fallback__dot") as HTMLElement).style.left;
    fallback.resize(1050, 720);
    const dots = host.querySelectorAll(".vx-wordmark-fallback__dot");
    expect(dots).toHaveLength(WORDMARK_CELL_COUNT);
    expect((dots[0] as HTMLElement).style.left).not.toBe(firstLeft);
    expect([...dots].every(dot => Number(dot.getAttribute("data-row")) >= 0 && Number(dot.getAttribute("data-row")) < 8)).toBe(true);
    fallback.dispose();
  });
});
