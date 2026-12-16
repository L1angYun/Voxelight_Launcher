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
  // jsdom cannot animate; the glide treats that as no motion, as in the other tests.
  Element.prototype.animate = vi.fn(() => ({ cancel() {} }) as unknown as Animation);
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
  delete (Element.prototype as { animate?: unknown }).animate;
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
    await render("Content with an error below it");
    // Pinned where it was before the layout takes the new content: nothing jumps.
    expect(height()).toBe(40);
    measure({ width: 300, height: 140 });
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
    await render("Loading");
    measure({ width: 300, height: 240 });
    clock.advance(30);
    const before = height();
    await render("Loaded");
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
    await render("Open");
    measure({ width: 300, height: 240 });
    clock.advance(60);
    const reached = height();
    await render("Shut");
    measure({ width: 300, height: 40 });
    expect(height()).toBeCloseTo(reached, 5);
    clock.advance(16);
    expect(height()).toBeLessThan(reached);
    for (let frame = 0; frame < 40; frame++) clock.advance(16);
    expect(box().style.height).toBe("");
  });

  it("keeps the box's own padding around the content it holds", async () => {
    await act(async () => root.render(live(
      <SizeGlide clock={clock} style={{ boxSizing: "border-box", paddingTop: "8px", paddingBottom: "4px", borderBottom: "1px solid" }}><p>Body</p></SizeGlide>,
    )));
    measure({ width: 300, height: 40 });
    await act(async () => root.render(live(
      <SizeGlide clock={clock} style={{ boxSizing: "border-box", paddingTop: "8px", paddingBottom: "4px", borderBottom: "1px solid" }}><p>Body and more</p></SizeGlide>,
    )));
    measure({ width: 300, height: 90 });
    expect(height()).toBe(40 + 13);
    expect(box().style.overflowY).toBe("clip");
    for (let frame = 0; frame < 30; frame++) clock.advance(16);
    expect(box().style.overflowY).toBe("");
  });

  it("hides instead of clipping in a scroll box, so no scroll bar flashes and its position stays", async () => {
    await act(async () => root.render(live(<SizeGlide clock={clock} style={{ overflowY: "auto" }}><p>Body</p></SizeGlide>)));
    measure({ width: 300, height: 40 });
    await act(async () => root.render(live(<SizeGlide clock={clock} style={{ overflowY: "auto" }}><p>Body and more</p></SizeGlide>)));
    measure({ width: 300, height: 90 });
    expect(box().style.overflowY).toBe("hidden");
    for (let frame = 0; frame < 30; frame++) clock.advance(16);
    expect(box().style.overflowY).toBe("auto");
  });

  it("follows a window being resized instead of gliding after it", async () => {
    await render();
    measure({ width: 300, height: 40 });
    await render("Wrapped again");
    measure({ width: 220, height: 80 });
    clock.advance(16);
    expect(box().style.height).toBe("");
  });

  it("follows what no content change brought, such as a part inside that glides on its own", async () => {
    await render();
    measure({ width: 300, height: 40 });
    measure({ width: 300, height: 52 });
    expect(box().style.height).toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(false);
  });

  it("lets go next frame when the content changed but not its size", async () => {
    await render();
    measure({ width: 300, height: 40 });
    await render("Same size");
    expect(height()).toBe(40);
    clock.advance(16);
    expect(box().style.height).toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(false);
  });

  it("does not glide out of a box that was not laid out, such as a closed dialog", async () => {
    await render();
    measure({ width: 0, height: 0 });
    await render("Opened");
    measure({ width: 300, height: 200 });
    expect(box().style.height).toBe("");
  });

  it("stays still where nothing can animate", async () => {
    delete (Element.prototype as { animate?: unknown }).animate;
    await render("Still");
    measure({ width: 300, height: 40 });
    await render("Still more");
    measure({ width: 300, height: 140 });
    expect(box().style.height).toBe("");
  });

  it("takes the new size at once in Lite and with reduced motion", async () => {
    for (const setting of [{ effects: "lite" as const, reducedMotion: false }, { effects: "full" as const, reducedMotion: true }]) {
      Object.assign(appearance, setting);
      await render(`Content ${setting.effects}`);
      measure({ width: 300, height: 40 });
      await render(`More content ${setting.effects}`);
      measure({ width: 300, height: 140 });
      expect(box().style.height).toBe("");
      expect(box().hasAttribute("data-glide-clip")).toBe(false);
    }
  });

  it("glides the width as well only when asked", async () => {
    await act(async () => root.render(live(<SizeGlide clock={clock} axis="both"><p>Slots</p></SizeGlide>)));
    expect(box().dataset.axis).toBe("both");
    measure({ width: 200, height: 40 });
    await act(async () => root.render(live(<SizeGlide clock={clock} axis="both"><p>More slots</p></SizeGlide>)));
    measure({ width: 260, height: 40 });
    expect(Number.parseFloat(box().style.width)).toBe(200);
    clock.advance(16);
    expect(box().style.height).toBe("");
    expect(Number.parseFloat(box().style.width)).toBeGreaterThan(200);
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

    it("does not pin a box when a faded layer leaves, since that moves nothing", async () => {
      vi.useFakeTimers();
      const nest = (key: string) => act(async () => root.render(live(
        <SizeGlide clock={clock}><SizeGlide clock={clock} swapKey={key}><p>{key}</p></SizeGlide></SizeGlide>,
      )));
      await nest("mod");
      measure({ width: 300, height: 40 });
      await nest("modpack");
      clock.advance(16);
      const boxes = [...container.querySelectorAll<HTMLElement>(".vx-size-glide")];
      expect(boxes.map(item => item.style.height)).toEqual(["", ""]);
      await act(async () => { vi.advanceTimersByTime(MOTION.glide.outMs); });
      await act(async () => {});
      expect(layers()).toHaveLength(1);
      expect(boxes.map(item => item.style.height)).toEqual(["", ""]);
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
