// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MotionConfig } from "motion/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MOTION } from "../../design/motion";
import { curveFrom, easeAt, easeSlope, glideSeconds, type GlideClock } from "./glide";
import { SizeGlide } from "./SizeGlide";

const appearance: { effects: "full" | "lite"; reducedMotion: boolean } = { effects: "full", reducedMotion: false };
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearance }));

type Size = { width: number; height: number };
let observers: Array<{ callback: (entries: Array<{ contentRect: Size }>) => void; target?: Element }> = [];
class FakeResizeObserver {
  private readonly record: (typeof observers)[number];
  constructor(callback: (entries: Array<{ contentRect: Size }>) => void) {
    this.record = { callback };
    observers.push(this.record);
  }
  observe(target: Element) { this.record.target = target; }
  unobserve() {}
  disconnect() { observers = observers.filter(item => item !== this.record); }
}

function fakeClock() {
  let time = 1000, next = 1;
  const frames = new Map<number, (time: number) => void>();
  return {
    now: () => time,
    frame: (callback: (time: number) => void) => { const id = next++; frames.set(id, callback); return id; },
    cancel: (id: number) => { frames.delete(id); },
    advance(ms: number) {
      time += ms;
      const due = [...frames.values()];
      frames.clear();
      for (const callback of due) callback(time);
    },
  } satisfies GlideClock & { advance(ms: number): void };
}

let root: Root, container: HTMLDivElement, clock: ReturnType<typeof fakeClock>;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  observers = [];
  appearance.effects = "full";
  appearance.reducedMotion = false;
  clock = fakeClock();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const box = () => container.querySelector<HTMLElement>(".vx-size-glide")!;
const height = () => Number.parseFloat(box().style.height);
const measure = (size: Size) => act(() => {
  for (const observer of observers) observer.callback([{ contentRect: size }]);
});
// The test setup turns Motion off; these tests run the production motion.
const live = (children: ReactNode) => <MotionConfig skipAnimations={false} reducedMotion="never">{children}</MotionConfig>;
const render = (text = "Content", swapKey?: string) => act(async () => root.render(
  live(<SizeGlide clock={clock} swapKey={swapKey}><p>{text}</p></SizeGlide>),
));

describe("SizeGlide", () => {
  it("takes its first size as it is", async () => {
    await render();
    measure({ width: 300, height: 40 });
    expect(box().style.height).toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(false);
  });

  it("glides from the size on screen to the new one on the shared ease, clipping only on the way", async () => {
    await render();
    measure({ width: 300, height: 40 });
    measure({ width: 300, height: 140 });
    // Held where it was in the same frame the content grew: nothing jumps.
    expect(height()).toBe(40);
    expect(box().hasAttribute("data-glide-clip")).toBe(true);
    const ms = glideSeconds(100) * 1000;
    clock.advance(ms / 4);
    expect(height()).toBeCloseTo(40 + 100 * easeAt(MOTION.ease, .25), 5);
    clock.advance(ms / 4);
    expect(height()).toBeGreaterThan(40 + 100 * easeAt(MOTION.ease, .25));
    clock.advance(ms / 2);
    // Back to the layout's own size, and nothing clips the open box any more.
    expect(box().style.height).toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(false);
  });

  it("turns towards a new size from where it is without a jump or a brake", async () => {
    await render();
    measure({ width: 300, height: 40 });
    measure({ width: 300, height: 240 });
    clock.advance(30);
    const before = height();
    measure({ width: 300, height: 400 });
    expect(height()).toBeCloseTo(before, 5);
    clock.advance(16);
    const step = height() - before;
    expect(step).toBeGreaterThan(0);
    for (let frame = 0; frame < 40; frame++) clock.advance(16);
    expect(box().style.height).toBe("");
  });

  it("turns back when the content shrinks again mid-way", async () => {
    await render();
    measure({ width: 300, height: 40 });
    measure({ width: 300, height: 240 });
    clock.advance(60);
    const reached = height();
    measure({ width: 300, height: 40 });
    expect(height()).toBeCloseTo(reached, 5);
    clock.advance(16);
    expect(height()).toBeLessThan(reached);
    for (let frame = 0; frame < 40; frame++) clock.advance(16);
    expect(box().style.height).toBe("");
  });

  it("follows a window being resized at once instead of gliding after it", async () => {
    await render();
    measure({ width: 300, height: 40 });
    measure({ width: 220, height: 80 });
    expect(box().style.height).toBe("");
  });

  it("does not glide out of a box that was not laid out, such as a closed dialog", async () => {
    await render();
    measure({ width: 0, height: 0 });
    measure({ width: 300, height: 200 });
    expect(box().style.height).toBe("");
  });

  it("stays still where the app has turned motion off", async () => {
    await act(async () => root.render(<SizeGlide clock={clock}><p>Still</p></SizeGlide>));
    measure({ width: 300, height: 40 });
    measure({ width: 300, height: 140 });
    expect(box().style.height).toBe("");
  });

  it("takes the new size at once in Lite and with reduced motion", async () => {
    for (const setting of [{ effects: "lite" as const, reducedMotion: false }, { effects: "full" as const, reducedMotion: true }]) {
      Object.assign(appearance, setting);
      await render(`Content ${setting.effects}`);
      measure({ width: 300, height: 40 });
      measure({ width: 300, height: 140 });
      expect(box().style.height).toBe("");
      expect(box().hasAttribute("data-glide-clip")).toBe(false);
    }
  });

  it("glides the width as well only when asked", async () => {
    await act(async () => root.render(live(<SizeGlide clock={clock} axis="both"><p>Slots</p></SizeGlide>)));
    expect(box().dataset.axis).toBe("both");
    measure({ width: 200, height: 40 });
    measure({ width: 260, height: 40 });
    expect(Number.parseFloat(box().style.width)).toBe(200);
    expect(box().style.height).toBe("");
    for (let frame = 0; frame < 30; frame++) clock.advance(16);
    expect(box().style.width).toBe("");
  });

  describe("replaced content", () => {
    const layers = () => [...container.querySelectorAll<HTMLElement>(".vx-size-glide__layer")];

    it("keeps the old content as an inert layer on top while the new one arrives, then lets it go", async () => {
      vi.useFakeTimers();
      await render("Mods", "mod");
      await render("Modpacks", "modpack");
      expect(layers().map(layer => layer.textContent)).toEqual(["Modpacks", "Mods"]);
      const [incoming, outgoing] = layers();
      expect(incoming.hasAttribute("inert")).toBe(false);
      expect(outgoing.hasAttribute("inert")).toBe(true);
      expect(outgoing.getAttribute("aria-hidden")).toBe("true");
      expect(outgoing.hasAttribute("data-leaving")).toBe(true);
      expect(box().hasAttribute("data-glide-clip")).toBe(true);
      await act(async () => { vi.advanceTimersByTime(MOTION.glide.outMs); });
      expect(layers().map(layer => layer.textContent)).toEqual(["Modpacks"]);
      expect(box().hasAttribute("data-glide-clip")).toBe(false);
    });

    it("brings the same content back when the choice returns before it has gone", async () => {
      await render("Mods", "mod");
      const first = container.querySelector("p");
      await render("Modpacks", "modpack");
      await render("Mods", "mod");
      expect(container.querySelector("p")).toBe(first);
      expect(layers()[0].hasAttribute("inert")).toBe(false);
    });

    it("swaps at once in Lite, where only the new content fades in", async () => {
      appearance.effects = "lite";
      await render("Mods", "mod");
      await render("Modpacks", "modpack");
      expect(layers().map(layer => layer.textContent)).toEqual(["Modpacks"]);
    });
  });
});

describe("glide timing", () => {
  it("scales with the distance between the content and the slow tokens", () => {
    expect(glideSeconds(8)).toBe(MOTION.duration.content);
    expect(glideSeconds(MOTION.glide.referencePx)).toBeCloseTo(MOTION.duration.enter, 6);
    expect(glideSeconds(-MOTION.glide.referencePx)).toBeCloseTo(MOTION.duration.enter, 6);
    expect(glideSeconds(100)).toBeGreaterThan(glideSeconds(60));
    expect(glideSeconds(2000)).toBe(MOTION.glide.maxSeconds);
  });

  it("starts a new glide on the shared ease and keeps a faster box's speed", () => {
    expect(curveFrom(0)).toEqual(MOTION.ease);
    expect(curveFrom(-3)).toEqual(MOTION.ease);
    const fast = curveFrom(9);
    expect(easeSlope(fast, 0)).toBeCloseTo(9, 3);
    expect(easeAt(fast, 1)).toBe(1);
    // Never past the target.
    for (let x = 0; x <= 1; x += .05) expect(easeAt(fast, x)).toBeLessThanOrEqual(1 + 1e-9);
  });
});
