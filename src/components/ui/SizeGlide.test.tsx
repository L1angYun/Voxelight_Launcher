// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MotionConfig } from "motion/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { MOTION } from "../../design/motion";
import { curveFrom, easeAt, easeSlope, glideSeconds, type GlideClock } from "./glide";
import { SizeGlide } from "./SizeGlide";

const appearance: { effects: "full" | "lite"; reducedMotion: boolean } = { effects: "full", reducedMotion: false };
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearance }));

type Size = { width: number; height: number };

// jsdom has no layout. The innermost content is as large as the test says; a box is
// as large as its pinned length or its content, and a content as large as the box
// nested in it. A box's own padding and border sit around its content.
let given: Size = { width: 0, height: 0 };
function laidOut(element: Element): Size {
  if (element.classList.contains("vx-size-glide")) {
    const box = element as HTMLElement;
    const inner = laidOut(box.querySelector(":scope > .vx-size-glide__content")!);
    const style = getComputedStyle(box);
    const sum = (...values: string[]) => values.reduce((total, value) => total + (Number.parseFloat(value) || 0), 0);
    const y = sum(style.paddingTop, style.paddingBottom, style.borderTopWidth, style.borderBottomWidth);
    const x = sum(style.paddingLeft, style.paddingRight, style.borderLeftWidth, style.borderRightWidth);
    return {
      width: box.style.width ? Number.parseFloat(box.style.width) : inner.width + x,
      height: box.style.height ? Number.parseFloat(box.style.height) : inner.height + y,
    };
  }
  const nested = element.querySelector(".vx-size-glide");
  if (nested && element.classList.contains("vx-size-glide__content")) {
    const layer = element.querySelector(":scope > .vx-size-glide__layer:not([data-leaving])") ?? element;
    const box = layer.querySelector(".vx-size-glide");
    if (box) return laidOut(box);
  }
  return given;
}

// A ResizeObserver that reports what changed since its last report, as a browser
// does once per frame after the layout.
let observers: FakeResizeObserver[] = [];
class FakeResizeObserver {
  readonly reported = new Map<Element, Size>();
  constructor(readonly callback: (entries: Array<{ target: Element; contentRect: Size }>) => void) {
    observers.push(this);
  }
  observe(target: Element) { this.reported.set(target, { width: -1, height: -1 }); }
  unobserve(target: Element) { this.reported.delete(target); }
  disconnect() { observers = observers.filter(item => item !== this); }
  deliver() {
    const entries: Array<{ target: Element; contentRect: Size }> = [];
    for (const [target, before] of this.reported) {
      const size = laidOut(target);
      if (size.width === before.width && size.height === before.height) continue;
      this.reported.set(target, size);
      entries.push({ target, contentRect: size });
    }
    if (entries.length) this.callback(entries);
  }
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
const sizes = Object.getOwnPropertyDescriptors(HTMLElement.prototype);
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, get() { return laidOut(this).width; } });
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, get() { return laidOut(this).height; } });
  // jsdom cannot animate; the glide treats that as no motion, as in the other tests.
  Element.prototype.animate = vi.fn(() => ({ cancel() {} }) as unknown as Animation);
  observers = [];
  given = { width: 0, height: 0 };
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
  for (const name of ["offsetWidth", "offsetHeight"] as const) Object.defineProperty(HTMLElement.prototype, name, sizes[name]);
  delete (Element.prototype as { animate?: unknown }).animate;
});

const box = () => container.querySelector<HTMLElement>(".vx-size-glide")!;
const height = () => Number.parseFloat(box().style.height);
/**
 * One frame in a browser's order: the animation frame callbacks first, then the
 * layout, then the ResizeObserver reports, then the paint.
 */
const frame = (ms = 16) => act(() => {
  clock.advance(ms);
  for (const observer of [...observers]) observer.deliver();
});
/** Lays the content out at this size without a change to the document (a window, a font, an image). */
const resize = (size: Size) => { given = size; return frame(); };
// The test setup turns Motion off; these tests run the production motion.
const live = (children: ReactNode) => <MotionConfig skipAnimations={false} reducedMotion="never">{children}</MotionConfig>;
/** Commits new content that the layout will give this size. */
const show = (node: ReactNode, size?: Size) => {
  if (size) given = size;
  return act(async () => root.render(live(node)));
};
const render = (text = "Content", size?: Size, swapKey?: string) =>
  show(<SizeGlide clock={clock} swapKey={swapKey}><p>{text}</p></SizeGlide>, size);

describe("SizeGlide", () => {
  it("takes its first size as it is", async () => {
    await render("Content", { width: 300, height: 40 });
    await frame();
    expect(box().style.height).toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(false);
  });

  it("glides from the size on screen to the new one on the shared ease, clipping only on the way", async () => {
    await render("Content", { width: 300, height: 40 });
    await frame();
    await render("Content with an error below it", { width: 300, height: 140 });
    // Pinned where it was before the layout takes the new content: nothing jumps.
    expect(height()).toBe(40);
    expect(box().hasAttribute("data-glide-clip")).toBe(true);
    const ms = glideSeconds(100) * 1000;
    await frame(ms / 4);
    expect(height()).toBeCloseTo(40 + 100 * easeAt(MOTION.ease, .25), 5);
    await frame(ms / 4);
    expect(height()).toBeGreaterThan(40 + 100 * easeAt(MOTION.ease, .25));
    expect(height()).toBeLessThan(140);
    await frame(ms / 2);
    // Back to the layout's own size, and nothing clips the open box any more.
    expect(box().style.height).toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(false);
  });

  it("passes through sizes between the two on every frame", async () => {
    await render("Content", { width: 300, height: 55 });
    await frame();
    await render("Content and an error", { width: 300, height: 173 });
    const seen: number[] = [];
    for (let index = 0; index < 30 && box().style.height; index++) {
      await frame();
      if (box().style.height) seen.push(height());
    }
    expect(seen.length).toBeGreaterThan(5);
    for (const [index, value] of seen.entries()) {
      expect(value).toBeGreaterThan(55);
      expect(value).toBeLessThan(173);
      if (index) expect(value).toBeGreaterThan(seen[index - 1]);
    }
  });

  it("turns towards a new size from where it is without a jump or a brake", async () => {
    await render("Content", { width: 300, height: 40 });
    await frame();
    await render("Loading", { width: 300, height: 240 });
    await frame(30);
    const before = height();
    await render("Loaded", { width: 300, height: 400 });
    expect(height()).toBeCloseTo(before, 5);
    await frame();
    const step = height() - before;
    expect(step).toBeGreaterThan(0);
    for (let index = 0; index < 40; index++) await frame();
    expect(box().style.height).toBe("");
  });

  it("turns back when the content shrinks again mid-way", async () => {
    await render("Content", { width: 300, height: 40 });
    await frame();
    await render("Open", { width: 300, height: 240 });
    await frame(60);
    const reached = height();
    await render("Shut", { width: 300, height: 40 });
    expect(height()).toBeCloseTo(reached, 5);
    await frame();
    expect(height()).toBeLessThan(reached);
    for (let index = 0; index < 40; index++) await frame();
    expect(box().style.height).toBe("");
  });

  it("does not shrink towards content still waiting for its answer, then glides once to the answer", async () => {
    await render("Logs", { width: 300, height: 330 });
    await frame();
    // The next section is loading; its placeholder waits unseen and takes no height.
    const waiting = (shown: boolean) => <SizeGlide clock={clock}><div className="vx-loading-swap" data-loading="">
      <p className="vx-loading-swap__placeholder" data-waiting={shown ? undefined : ""}>Loading</p></div></SizeGlide>;
    await show(waiting(false), { width: 300, height: 120 });
    for (let index = 0; index < 10; index++) await frame();
    expect(height()).toBe(330);
    await resize({ width: 300, height: 100 });
    expect(height()).toBe(330);
    // The answer comes, taller than the old section: one glide up, never down first.
    await show(<SizeGlide clock={clock}><div className="vx-loading-swap"><p>Rows</p></div></SizeGlide>, { width: 300, height: 563 });
    let previous = 330;
    for (let index = 0; index < 40 && box().style.height; index++) {
      await frame();
      if (!box().style.height) break;
      expect(height()).toBeGreaterThanOrEqual(previous);
      previous = height();
    }
    expect(box().style.height).toBe("");
  });

  it("shrinks to a loading placeholder once it shows", async () => {
    await render("Logs", { width: 300, height: 330 });
    await frame();
    const loading = (shown: boolean) => <SizeGlide clock={clock}><div className="vx-loading-swap" data-loading="">
      <p className="vx-loading-swap__placeholder" data-waiting={shown ? undefined : ""}>Loading</p></div></SizeGlide>;
    await show(loading(false), { width: 300, height: 120 });
    await frame();
    expect(height()).toBe(330);
    await show(loading(true), { width: 300, height: 200 });
    await frame();
    expect(height()).toBeLessThan(330);
    for (let index = 0; index < 40; index++) await frame();
    expect(box().style.height).toBe("");
  });

  it("keeps the box's own padding around the content it holds", async () => {
    const padded = (text: string, size: Size) => show(
      <SizeGlide clock={clock} style={{ boxSizing: "border-box", paddingTop: "8px", paddingBottom: "4px", borderBottom: "1px solid" }}><p>{text}</p></SizeGlide>, size);
    await padded("Body", { width: 300, height: 40 });
    await frame();
    await padded("Body and more", { width: 300, height: 90 });
    expect(height()).toBe(40 + 13);
    expect(box().style.overflowY).toBe("clip");
    await frame();
    expect(height()).toBeGreaterThan(40 + 13);
    for (let index = 0; index < 30; index++) await frame();
    expect(box().style.overflowY).toBe("");
  });

  it("hides instead of clipping in a scroll box, so no scroll bar flashes and its position stays", async () => {
    const scroller = (text: string, size: Size) => show(<SizeGlide clock={clock} style={{ overflowY: "auto" }}><p>{text}</p></SizeGlide>, size);
    await scroller("Body", { width: 300, height: 40 });
    await frame();
    await scroller("Body and more", { width: 300, height: 90 });
    expect(box().style.overflowY).toBe("hidden");
    for (let index = 0; index < 30; index++) await frame();
    expect(box().style.overflowY).toBe("auto");
  });

  it("follows a window being resized instead of gliding after it", async () => {
    await render("Content", { width: 300, height: 40 });
    await frame();
    await render("Content and more", { width: 300, height: 140 });
    await frame();
    expect(box().style.height).not.toBe("");
    // The content wraps again in a narrower window while the box is on its way.
    await resize({ width: 220, height: 180 });
    await frame();
    expect(box().style.height).toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(false);
  });

  it("starts a new glide after a width change asked to let go, instead of dropping it next frame", async () => {
    await render("Content", { width: 300, height: 40 });
    await frame();
    await render("Content and more", { width: 300, height: 140 });
    await frame();
    expect(box().style.height).not.toBe("");
    // The window narrows: the observer asks the box to let go on the next frame.
    await resize({ width: 220, height: 180 });
    // New content lands before that frame; the box must glide from where it is.
    await render("Changed again", { width: 220, height: 80 });
    await frame();
    expect(box().style.height).not.toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(true);
    for (let index = 0; index < 30; index++) await frame();
    expect(box().style.height).toBe("");
  });

  // Inner content can cross the dialog's animated height while it closes.
  // offsetHeight rounds that content even though the outer height is fractional.
  async function catchUpDuringResize() {
    await render("Login", { width: 510, height: 440 });
    await frame();
    await render("Cancelled", { width: 510, height: 320 });
    const ms = glideSeconds(120) * 1000;
    clock.advance(ms / 4);
    const shown = height();
    expect(shown).toBeGreaterThan(320);
    expect(shown).toBeLessThan(440);
    given = { width: 510, height: Math.round(shown) };
    for (const observer of [...observers]) observer.deliver();
    return shown;
  }

  it("keeps the measured box intact during resize delivery and releases it on the next frame", async () => {
    const shown = await catchUpDuringResize();
    expect(height()).toBe(shown);
    expect(box().hasAttribute("data-glide-clip")).toBe(true);
    await frame();
    expect(box().style.height).toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(false);
    await frame();
    expect(box().style.height).toBe("");
  });

  it("cancels that release if the content changes again before the frame", async () => {
    const shown = await catchUpDuringResize();
    await render("Retry", { width: 510, height: 520 });
    expect(height()).toBe(shown);
    await frame();
    expect(height()).toBeGreaterThan(shown);
    expect(height()).toBeLessThan(520);
    await frame(1000);
    expect(box().style.height).toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(false);
  });

  it("releases a settled width next frame while the height keeps gliding", async () => {
    const slots = (text: string, size: Size) => show(<SizeGlide clock={clock} axis="both"><p>{text}</p></SizeGlide>, size);
    await slots("Slots", { width: 320, height: 40 });
    await frame();
    await slots("More slots", { width: 440, height: 160 });
    const ms = glideSeconds(120) * 1000;
    clock.advance(ms / 4);
    const shown = Number.parseFloat(box().style.width);
    expect(shown).toBeGreaterThan(320);
    expect(shown).toBeLessThan(440);
    given = { width: Math.round(shown), height: 160 };
    for (const observer of [...observers]) observer.deliver();
    expect(Number.parseFloat(box().style.width)).toBe(shown);
    await frame();
    expect(box().style.width).toBe("");
    expect(height()).toBeLessThan(160);
    expect(box().hasAttribute("data-glide-clip")).toBe(true);
    await frame(ms);
    expect(box().style.height).toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(false);
  });

  it("follows what no content change brought, such as a part inside that glides on its own", async () => {
    await render("Content", { width: 300, height: 40 });
    await frame();
    await resize({ width: 300, height: 52 });
    expect(box().style.height).toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(false);
  });

  it("lets go at once when the content changed but not its size, so nothing is pinned or clipped", async () => {
    await render("Content", { width: 300, height: 40 });
    await frame();
    await render("Same size", { width: 300, height: 40 });
    expect(box().style.height).toBe("");
    expect(box().hasAttribute("data-glide-clip")).toBe(false);
  });

  it("never pins a box for typing into a field inside it", async () => {
    const field = (value: string) => show(
      <SizeGlide clock={clock}><input value={value} onChange={() => {}} /></SizeGlide>, { width: 300, height: 40 });
    await field("St");
    await frame();
    const writes: string[] = [];
    const watch = new MutationObserver(records => { for (const record of records) writes.push(record.attributeName ?? ""); });
    watch.observe(box(), { attributes: true });
    await field("Steve");
    await act(async () => {});
    watch.disconnect();
    expect(writes).toEqual([]);
  });

  it("does not glide out of a box that was not laid out, such as a closed dialog", async () => {
    await render("Content", { width: 0, height: 0 });
    await frame();
    await render("Opened", { width: 300, height: 200 });
    expect(box().style.height).toBe("");
  });

  it("glides open from nothing where the parent gives an empty box no width", async () => {
    // A grid with `justify-items: start` lays an empty box out at 0 by 0: small, but on the page.
    const rects = Object.getOwnPropertyDescriptor(Element.prototype, "getClientRects")!;
    Element.prototype.getClientRects = () => [new DOMRect()] as unknown as DOMRectList;
    onTestFinished(() => { Object.defineProperty(Element.prototype, "getClientRects", rects); });
    await render("", { width: 0, height: 0 });
    await frame();
    await render("Opened", { width: 300, height: 200 });
    expect(height()).toBe(0);
    await frame(glideSeconds(200) * 250);
    expect(height()).toBeCloseTo(200 * easeAt(MOTION.ease, .25), 5);
  });

  it("stays still where nothing can animate", async () => {
    delete (Element.prototype as { animate?: unknown }).animate;
    await render("Still", { width: 300, height: 40 });
    await frame();
    await render("Still more", { width: 300, height: 140 });
    expect(box().style.height).toBe("");
  });

  it("takes the new size at once in Lite and with reduced motion", async () => {
    for (const setting of [{ effects: "lite" as const, reducedMotion: false }, { effects: "full" as const, reducedMotion: true }]) {
      Object.assign(appearance, setting);
      await render(`Content ${setting.effects}`, { width: 300, height: 40 });
      await frame();
      await render(`More content ${setting.effects}`, { width: 300, height: 140 });
      expect(box().style.height).toBe("");
      expect(box().hasAttribute("data-glide-clip")).toBe(false);
    }
  });

  it("glides the width as well only when asked", async () => {
    const slots = (text: string, size: Size) => show(<SizeGlide clock={clock} axis="both"><p>{text}</p></SizeGlide>, size);
    await slots("Slots", { width: 200, height: 40 });
    expect(box().dataset.axis).toBe("both");
    await frame();
    await slots("More slots", { width: 260, height: 40 });
    expect(Number.parseFloat(box().style.width)).toBe(200);
    await frame();
    expect(box().style.height).toBe("");
    expect(Number.parseFloat(box().style.width)).toBeGreaterThan(200);
    for (let index = 0; index < 30; index++) await frame();
    expect(box().style.width).toBe("");
  });

  it("clips only across the side that moves when it glides its width", async () => {
    const slots = (text: string, size: Size) => show(<SizeGlide clock={clock} axis="width"><p>{text}</p></SizeGlide>, size);
    await slots("Slots", { width: 200, height: 40 });
    await frame();
    await slots("More slots", { width: 260, height: 40 });
    expect(box().style.overflowX).toBe("clip");
    expect(box().style.overflowY).toBe("");
    for (let index = 0; index < 30; index++) await frame();
    expect(box().style.overflowX).toBe("");
  });

  it("keeps a box still when a newer box inside it glides open, which it then follows", async () => {
    const nest = (open: boolean | null, size?: Size) => show(
      <SizeGlide clock={clock}><p>Head</p>{open === null ? null : <SizeGlide clock={clock} swapKey={open ? "open" : "shut"}>{open ? <p>Error</p> : null}</SizeGlide>}</SizeGlide>, size);
    await nest(null, { width: 300, height: 0 });
    await frame();
    // The inner box arrives later than the outer one, so its observer reports after it.
    await nest(false, { width: 300, height: 0 });
    await frame();
    await nest(true, { width: 300, height: 60 });
    const [outer, inner] = [...container.querySelectorAll<HTMLElement>(".vx-size-glide")];
    expect(inner.style.height).toBe("0px");
    expect(outer.style.height).toBe("");
    await frame();
    expect(Number.parseFloat(inner.style.height)).toBeGreaterThan(0);
    expect(outer.style.height).toBe("");
  });

  describe("replaced content", () => {
    const layers = () => [...container.querySelectorAll<HTMLElement>(".vx-size-glide__layer")];

    it("keeps the old content as an inert layer on top while the new one arrives, then lets it go", async () => {
      vi.useFakeTimers();
      await render("Mods", undefined, "mod");
      await render("Modpacks", undefined, "modpack");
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
      await render("Mods", undefined, "mod");
      const first = container.querySelector("p");
      await render("Modpacks", undefined, "modpack");
      await render("Mods", undefined, "mod");
      expect(container.querySelector("p")).toBe(first);
      expect(layers()[0].hasAttribute("inert")).toBe(false);
    });

    it("glides a closing part shut while its content fades out, instead of snapping to nothing", async () => {
      vi.useFakeTimers();
      const part = (open: boolean, size: Size) => show(
        <SizeGlide clock={clock} swapKey={open ? "open" : "shut"}>{open ? <p>Error</p> : null}</SizeGlide>, size);
      await part(true, { width: 300, height: 60 });
      await frame();
      await part(false, { width: 300, height: 0 });
      expect(height()).toBe(60);
      await frame();
      expect(height()).toBeGreaterThan(0);
      expect(height()).toBeLessThan(60);
      expect(layers().some(layer => layer.hasAttribute("data-leaving"))).toBe(true);
    });

    it("does not pin a box when a faded layer leaves, since that moves nothing", async () => {
      vi.useFakeTimers();
      const nest = (key: string) => show(
        <SizeGlide clock={clock}><SizeGlide clock={clock} swapKey={key}><p>{key}</p></SizeGlide></SizeGlide>, { width: 300, height: 40 });
      await nest("mod");
      await frame();
      await nest("modpack");
      await frame();
      const boxes = [...container.querySelectorAll<HTMLElement>(".vx-size-glide")];
      expect(boxes.map(item => item.style.height)).toEqual(["", ""]);
      await act(async () => { vi.advanceTimersByTime(MOTION.glide.outMs); });
      await act(async () => {});
      expect(layers()).toHaveLength(1);
      expect(boxes.map(item => item.style.height)).toEqual(["", ""]);
    });

    it("swaps at once in Lite, where only the new content fades in", async () => {
      appearance.effects = "lite";
      await render("Mods", undefined, "mod");
      await render("Modpacks", undefined, "modpack");
      expect(layers().map(layer => layer.textContent)).toEqual(["Modpacks"]);
    });

    it("fades the content in from nothing each time it comes back in Lite", async () => {
      appearance.effects = "lite";
      // A layer is opaque unless something fades it, as in a browser.
      const opaque = document.createElement("style");
      opaque.textContent = ".vx-size-glide__layer { opacity: 1; }";
      document.head.append(opaque);
      onTestFinished(() => opaque.remove());
      // A finished fade holds its last frame, as a browser's fill does.
      const animate = vi.fn(function (this: HTMLElement, frames: Keyframe[]) {
        this.style.opacity = String(frames[frames.length - 1].opacity);
        return { cancel: () => { this.style.opacity = ""; } } as unknown as Animation;
      });
      Element.prototype.animate = animate as unknown as typeof Element.prototype.animate;
      for (const key of ["open", "shut", "open", "shut", "open"]) await render(key, undefined, key);
      const starts = animate.mock.calls.map(([frames]) => String((frames as Keyframe[])[0].opacity));
      expect(starts.length).toBe(4);
      expect(starts).toEqual(["0", "0", "0", "0"]);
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
