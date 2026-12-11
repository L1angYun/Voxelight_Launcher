// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useJellyControl } from "../../components/ui/useJellyControl";

function TestControl({ staticMotion = false }: { staticMotion?: boolean }) {
  const jelly = useJellyControl<HTMLDivElement>(staticMotion);
  return createElement("div", { ref: jelly.ref, className: "jelly-host", ...jelly.handlers }, "Host");
}

describe("useJellyControl settle cleanup", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("clears transient jelly variables and sets data-glass-live='false' while preserving --jelly-matrix after springs settle", async () => {
    const rafQueue = new Map<number, (now: number) => void>();
    let rafId = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: (now: number) => void) => {
      const id = ++rafId;
      rafQueue.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      rafQueue.delete(id);
    });

    await act(async () => {
      root.render(createElement(TestControl, { staticMotion: false }));
    });
    const host = container.querySelector<HTMLElement>(".jelly-host")!;
    expect(host.dataset.glassLive).toBe("false");

    await act(async () => {
      host.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0, clientX: 10, clientY: 10 }));
    });
    let now = 0;
    for (let i = 0; i < 6 && rafQueue.size > 0; i += 1) {
      const [id, cb] = [...rafQueue][0];
      rafQueue.delete(id);
      now += 16;
      await act(async () => cb(now));
    }
    expect(host.dataset.glassLive).toBe("true");
    expect(host.style.getPropertyValue("--jelly-press")).not.toBe("");
    expect(host.style.getPropertyValue("--jelly-matrix")).not.toBe("");

    await act(async () => {
      host.dispatchEvent(new MouseEvent("pointerup", { bubbles: true }));
    });
    for (let i = 0; i < 120 && rafQueue.size > 0; i += 1) {
      const [id, cb] = [...rafQueue][0];
      rafQueue.delete(id);
      now += 16;
      await act(async () => cb(now));
    }

    expect(rafQueue.size).toBe(0);
    expect(host.dataset.glassLive).toBe("false");
    expect(host.style.getPropertyValue("--jelly-matrix")).toMatch(/^matrix\(/);
    expect(host.style.getPropertyValue("--jelly-press")).toBe("");
    expect(host.style.getPropertyValue("--jelly-bend-x")).toBe("");
    expect(host.style.getPropertyValue("--jelly-bend-y")).toBe("");
    expect(host.style.getPropertyValue("--jelly-stretch")).toBe("");
    expect(host.style.getPropertyValue("--jelly-heading")).toBe("");
    expect(host.style.getPropertyValue("--jelly-energy")).toBe("");
  });

  it("sways a held pill a little and smoothly while the pointer wiggles", async () => {
    const rafQueue = new Map<number, (now: number) => void>();
    let rafId = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: (now: number) => void) => {
      const id = ++rafId;
      rafQueue.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      rafQueue.delete(id);
    });
    await act(async () => {
      root.render(createElement(TestControl, { staticMotion: false }));
    });
    const host = container.querySelector<HTMLElement>(".jelly-host")!;
    Object.defineProperty(host, "offsetWidth", { configurable: true, value: 240 });
    Object.defineProperty(host, "offsetHeight", { configurable: true, value: 44 });
    await act(async () => {
      host.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0, clientX: 100, clientY: 20 }));
    });
    let now = 0;
    let x = 100;
    let y = 20;
    const headings: number[] = [];
    const reaches: number[] = [];
    for (let frameIndex = 0; frameIndex < 90; frameIndex += 1) {
      // Eight one-pixel steps per frame, alternating axes, reversing every 15 frames: a wiggle.
      const sign = Math.floor(frameIndex / 15) % 2 === 0 ? 1 : -1;
      for (let step = 0; step < 8; step += 1) {
        if (step % 2 === 0) x += sign; else y += sign;
        await act(async () => {
          host.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: x, clientY: y }));
        });
      }
      const [id, cb] = [...rafQueue][0];
      rafQueue.delete(id);
      now += 16;
      await act(async () => cb(now));
      const matrix = host.style.getPropertyValue("--jelly-matrix").match(/-?[\d.]+/g)!.map(Number);
      // How far the pill's end (120 px from the middle) moves off its rest place, press lift aside.
      const lift = (matrix[0] + matrix[3]) / 2;
      reaches.push(Math.hypot(matrix[0] - lift, matrix[1]) * 120);
      const heading = Number(host.style.getPropertyValue("--jelly-heading"));
      if (Number(host.style.getPropertyValue("--jelly-stretch")) > 0.005) headings.push(heading);
    }
    // The cap is 6 px; the spring may overshoot it a little on the way.
    expect(Math.max(...reaches)).toBeLessThanOrEqual(8);
    // Between frames the stretch axis turns smoothly (mod 180 degrees), never snapping.
    for (let i = 1; i < headings.length; i += 1) {
      const turn = Math.abs(Math.atan2(Math.sin(2 * (headings[i] - headings[i - 1])), Math.cos(2 * (headings[i] - headings[i - 1])))) / 2;
      expect(turn).toBeLessThan(0.35);
    }
  });
});
