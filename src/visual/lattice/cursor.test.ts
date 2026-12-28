// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CURSOR_HALO_OUTSET_PX, mountCursorHalo, type CursorHalo } from "./cursor";
import { DotField } from "./dots";
import { bracketPoints, LATTICE } from "./grammar";

type Circle = { x: number; y: number; radius: number; alpha: number; square?: boolean };
let circles: Circle[];
let context: CanvasRenderingContext2D;
let callbacks: Map<number, FrameRequestCallback>;
let frameId: number;
let now: number;
let pageHidden: boolean;
let media: Record<string, boolean>;
let mediaListeners: Map<string, Set<() => void>>;
let halo: CursorHalo | null;
let originalMatchMedia: PropertyDescriptor | undefined;

function frame(time: number) {
  now = time;
  const pending = [...callbacks.values()];
  callbacks.clear();
  pending.forEach((callback) => callback(time));
}

function settle(start = 0, count = 120) {
  for (let index = 0; index < count; index += 1)
    frame(start + (index * 1000) / 60);
}

function pointer(element: Element, x: number, y: number, type = "pointermove") {
  element.dispatchEvent(
    new MouseEvent(type, { bubbles: true, clientX: x, clientY: y }),
  );
}

function box(
  element: HTMLElement,
  left: number,
  top: number,
  width: number,
  height: number,
) {
  element.style.borderRadius = "16px";
  vi.spyOn(element, "getBoundingClientRect").mockReturnValue({
    left,
    top,
    right: left + width,
    bottom: top + height,
    x: left,
    y: top,
    width,
    height,
    toJSON: () => ({}),
  });
}

function card() {
  const element = document.createElement("article");
  element.dataset.visualOwner = "lattice";
  element.setAttribute("aria-current", "true");
  element.innerHTML =
    '<span class="vx-lattice-frame vx-lattice-frame--selected" aria-hidden="true" style="visibility:visible"></span><button>Launch</button>';
  box(element, 200, 100, 400, 240);
  const button = element.querySelector("button")!;
  box(button, 480, 280, 100, 40);
  document.body.append(element);
  return {
    element,
    button,
    outline: element.querySelector<HTMLElement>(".vx-lattice-frame")!,
  };
}

function lens() {
  const element = document.createElement("div");
  element.dataset.visualOwner = "lens";
  element.innerHTML = '<button><span>Glass</span></button>';
  const button = element.querySelector("button")!;
  box(button, 10, 10, 200, 50);
  document.body.append(element);
  return { element, button, label: button.firstElementChild! };
}

function advanceAtRate(start: number, milliseconds: number, hz: number): number {
  const interval = 1000 / hz;
  let count = 0;
  for (let elapsed = interval; elapsed < milliseconds - 1e-6; elapsed += interval) {
    frame(start + elapsed);
    count++;
  }
  frame(start + milliseconds);
  return count + 1;
}

function beginCardMigration() {
  const fixture = card();
  halo = mountCursorHalo(document.body);
  pointer(document.body, 700, 600);
  settle();
  pointer(fixture.button, 530, 300);
  return { ...fixture, startedAt: (119 * 1000) / 60 };
}

/** The 400 x 240 card fixture's corner brackets (jsdom reports no radius), set out by the halo pad. */
const CARD_BRACKETS = bracketPoints(400 + 2 * CURSOR_HALO_OUTSET_PX, 240 + 2 * CURSOR_HALO_OUTSET_PX, CURSOR_HALO_OUTSET_PX, LATTICE.fine).length;

function expectCompleteCardContour(points: Circle[]) {
  // Four corner brackets, never one dotted line round the whole card.
  expect(points).toHaveLength(CARD_BRACKETS);
  for (const distances of [
    points.map(point => Math.abs(point.x - 194)),
    points.map(point => Math.abs(point.x - 606)),
    points.map(point => Math.abs(point.y - 94)),
    points.map(point => Math.abs(point.y - 346)),
  ]) expect(Math.min(...distances)).toBeLessThan(8);
  for (const point of points) {
    expect(point.alpha).toBeGreaterThan(.8);
    expect(point.square).toBe(true);
    expect(Math.min(Math.abs(point.x - 194), Math.abs(point.x - 606), Math.abs(point.y - 94), Math.abs(point.y - 346))).toBeLessThan(12);
  }
}

function migrationPath(hz: number) {
  const { element, startedAt } = beginCardMigration();
  advanceAtRate(startedAt, 500, hz);
  const middle = circles.map(point => ({ ...point }));
  advanceAtRate(startedAt + 500, 600, hz);
  const finished = circles.map(point => ({ ...point }));
  halo!.dispose();
  halo = null;
  element.remove();
  return { middle, finished };
}

beforeEach(() => {
  circles = [];
  callbacks = new Map();
  frameId = 0;
  now = 0;
  vi.spyOn(performance, "now").mockImplementation(() => now);
  pageHidden = false;
  halo = null;
  document.body.innerHTML = "";
  document.documentElement.dataset.effects = "full";
  document.documentElement.dataset.reducedMotion = "false";
  document.documentElement.dataset.highContrast = "false";
  media = { "(any-pointer: fine)": true, "(pointer: fine)": true };
  mediaListeners = new Map();
  originalMatchMedia = Object.getOwnPropertyDescriptor(window, "matchMedia");
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn((query: string) => {
      if (!mediaListeners.has(query)) mediaListeners.set(query, new Set());
      return {
        get matches() {
          return Boolean(media[query]);
        },
        media: query,
        addEventListener: (_event: string, callback: () => void) =>
          mediaListeners.get(query)!.add(callback),
        removeEventListener: (_event: string, callback: () => void) =>
          mediaListeners.get(query)!.delete(callback),
      };
    }),
  });
  vi.spyOn(document, "hidden", "get").mockImplementation(() => pageHidden);
  class SquarePath {
    rects: number[][] = [];
    rect(...rect: number[]) { this.rects.push(rect); }
  }
  vi.stubGlobal("Path2D", SquarePath);
  const record = (x: number, y: number, radius: number, square = false) => {
    const canvas = document.querySelector("canvas.vx-cursor-halo") as HTMLCanvasElement;
    const [, left = "0", top = "0"] = canvas.style.transform.match(/translate3d\(([^p]+)px, ([^p]+)px/) ?? [];
    // Test fixtures use DPR 1. Larger fixtures may reduce the bitmap backing scale.
    const ratio = Number(canvas.style.width.slice(0, -2)) / canvas.width;
    circles.push({ x: Number(left) + x * ratio, y: Number(top) + y * ratio, radius: radius * ratio, alpha: context.globalAlpha, square });
  };
  context = {
    clearRect: vi.fn(() => {
      circles = [];
    }),
    setTransform: vi.fn(),
    save: vi.fn(),
    rect: vi.fn(),
    clip: vi.fn(),
    restore: vi.fn(),
    beginPath: vi.fn(),
    moveTo: vi.fn(),
    fill: vi.fn((path?: SquarePath) => {
      for (const [x, y, width, height] of path?.rects ?? []) record(x + width / 2, y + height / 2, width / 2, true);
    }),
    globalAlpha: 1,
    fillStyle: "",
    arc: vi.fn((x: number, y: number, radius: number) => {
      record(x, y, radius);
    }),
  } as unknown as CanvasRenderingContext2D;
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(
    context as never,
  );
  vi.stubGlobal(
    "requestAnimationFrame",
    vi.fn((callback: FrameRequestCallback) => {
      callbacks.set(++frameId, callback);
      return frameId;
    }),
  );
  vi.stubGlobal(
    "cancelAnimationFrame",
    vi.fn((id: number) => callbacks.delete(id)),
  );
});

afterEach(() => {
  halo?.dispose();
  document.body.innerHTML = "";
  delete document.documentElement.dataset.effects;
  delete document.documentElement.dataset.reducedMotion;
  delete document.documentElement.dataset.highContrast;
  document.documentElement.style.removeProperty("--accent-indicator");
  document.documentElement.style.removeProperty("--accent");
  if (originalMatchMedia)
    Object.defineProperty(window, "matchMedia", originalMatchMedia);
  else Reflect.deleteProperty(window, "matchMedia");
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("Lattice cursor halo", () => {
  it("keeps dots on their way back from a control inside the bitmap instead of cutting them at an invisible box", () => {
    const { button } = card();
    halo = mountCursorHalo(document.body);
    pointer(button, 530, 300);
    settle();
    // A fast move off the card: the dots spring from its corners to the pointer
    // and are still far from it.
    pointer(document.body, 760, 520);
    frame(2100);
    frame(2117);
    const canvas = document.querySelector("canvas.vx-cursor-halo") as HTMLCanvasElement;
    const [, left = "0", top = "0"] = canvas.style.transform.match(/translate3d\(([^p]+)px, ([^p]+)px/) ?? [];
    const x0 = Number(left), y0 = Number(top);
    const x1 = x0 + parseFloat(canvas.style.width), y1 = y0 + parseFloat(canvas.style.height);
    expect(circles.length).toBeGreaterThan(0);
    // Some dots are still near the old position, far outside a pointer-sized box...
    expect(circles.some(circle => Math.hypot(circle.x - 760, circle.y - 520) > 100)).toBe(true);
    // ...and every one of them is drawn inside the bitmap.
    for (const circle of circles) {
      expect(circle.x - circle.radius).toBeGreaterThanOrEqual(x0);
      expect(circle.y - circle.radius).toBeGreaterThanOrEqual(y0);
      expect(circle.x + circle.radius).toBeLessThanOrEqual(x1);
      expect(circle.y + circle.radius).toBeLessThanOrEqual(y1);
    }
  });

  it("uses the contrast-safe indicator for pointer dots and refreshes it after a palette change", async () => {
    document.documentElement.style.setProperty("--accent", "#0078d4");
    document.documentElement.style.setProperty("--accent-indicator", "#527b2f");
    halo = mountCursorHalo(document.body);
    pointer(document.body, 400, 300); settle();
    expect(circles.length).toBeGreaterThan(0);
    expect(context.fillStyle).toBe("#527b2f");
    document.documentElement.style.setProperty("--accent-indicator", "#315f8a");
    await Promise.resolve(); frame(2000);
    expect(context.fillStyle).toBe("#315f8a");
  });

  it("ignores unrelated and animated ancestor style/class writes without forcing target layout", async () => {
    const { element, button } = card();
    const wrapper = document.createElement("section");
    element.before(wrapper); wrapper.append(element);
    const unrelated = document.createElement("div"); document.body.append(unrelated);
    halo = mountCursorHalo(document.body); pointer(button, 530, 300); settle();
    await Promise.resolve(); settle(2000);
    const read = vi.mocked(element.getBoundingClientRect); read.mockClear();
    for (let index = 0; index < 6; index++) {
      unrelated.style.transform = `translateX(${index}px)`;
      wrapper.style.transform = `translateY(${index}px)`;
      wrapper.className = `presentation-${index}`;
      await Promise.resolve();
    }
    expect(read).not.toHaveBeenCalled();
    expect(callbacks.size).toBe(0);
  });
  it("still observes ancestor accessibility state and root palette without pointer input", async () => {
    const { element, button, outline } = card();
    const wrapper = document.createElement("section"); element.before(wrapper); wrapper.append(element);
    halo = mountCursorHalo(document.body); pointer(button, 530, 300); settle();
    document.documentElement.style.setProperty("--text-primary", "#112233");
    await Promise.resolve(); frame(2000);
    expect(context.fillStyle).toBe("#112233");
    wrapper.setAttribute("inert", ""); await Promise.resolve();
    expect(element.hasAttribute("data-halo-owned")).toBe(false);
    expect(outline.style.visibility).toBe("visible");
    document.documentElement.style.removeProperty("--text-primary");
  });
  it("suspends for the owning overture attribute without observing presentation styles", async () => {
    const overture = document.createElement("div"); overture.className = "vx-overture-root";
    overture.dataset.overturePlaying = "false"; document.body.append(overture);
    halo = mountCursorHalo(overture); pointer(document.body, 400, 300); settle();
    overture.dataset.overturePlaying = "true"; await Promise.resolve();
    expect(circles).toHaveLength(0); expect(callbacks.size).toBe(0);
  });
  it("clears a settled keyboard contour when its ancestor becomes inert", async () => {
    const { element, button, outline } = card();
    const wrapper = document.createElement("section"); element.before(wrapper); wrapper.append(element);
    halo = mountCursorHalo(document.body);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    button.focus(); settle(); expect(circles.length).toBeGreaterThanOrEqual(12);
    wrapper.setAttribute("inert", ""); await Promise.resolve();
    expect(circles).toHaveLength(0); expect(callbacks.size).toBe(0);
    expect(outline.style.visibility).toBe("visible");
  });
  it("stops drawing a settled pointer and restarts for movement and a press", () => {
    halo = mountCursorHalo(document.body);
    pointer(document.body, 400, 300); settle();
    expect(callbacks.size).toBe(0);
    const draws = vi.mocked(context.clearRect).mock.calls.length;
    settle(2000);
    expect(vi.mocked(context.clearRect).mock.calls.length).toBe(draws);
    pointer(document.body, 480, 320);
    expect(callbacks.size).toBe(1);
    settle(4000); expect(callbacks.size).toBe(0);
    expect(circles[30]).toMatchObject({ x: 480, y: 320 });
    pointer(document.body, 480, 320, "pointerdown");
    expect(callbacks.size).toBe(1);
    settle(6000); expect(callbacks.size).toBe(0);
  });

  it("stops a settled card contour and resumes for scroll and keyboard handoff", () => {
    const first = card(); const second = card();
    box(second.element, 650, 400, 250, 220); box(second.button, 660, 410, 100, 40);
    halo = mountCursorHalo(document.body);
    pointer(first.button, 530, 300); settle();
    expect(callbacks.size).toBe(0);
    document.dispatchEvent(new Event("scroll"));
    expect(callbacks.size).toBe(1);
    settle(2000); expect(callbacks.size).toBe(0);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    second.button.focus();
    expect(callbacks.size).toBe(1);
    settle(4000); expect(callbacks.size).toBe(0);
    expect(first.element.hasAttribute("data-halo-owned")).toBe(false);
    expect(second.element.dataset.haloOwned).toBe("true");
  });

  it("releases a settled target removed from the document without another pointer event", async () => {
    const { element, button, outline } = card();
    halo = mountCursorHalo(document.body); pointer(button, 530, 300); settle();
    element.remove(); await Promise.resolve();
    expect(element.hasAttribute("data-halo-owned")).toBe(false);
    expect(outline.style.visibility).toBe("visible");
    settle(2000); expect(callbacks.size).toBe(0);
    expect(circles).toHaveLength(31);
  });

  // The accent tokens live in an adopted stylesheet, so a system accent that
  // arrives after the halo mounted touches no attribute the halo watched: the
  // ring stayed the default blue on a pink theme.
  it("takes the accent again when the launcher marks a new accent on the root", async () => {
    const sheet = document.createElement("style");
    sheet.textContent = ":root { --accent-indicator: #527b2f; }";
    document.head.append(sheet);
    halo = mountCursorHalo(document.body);
    pointer(document.body, 400, 300); settle();
    expect(context.fillStyle).toBe("#527b2f");
    sheet.textContent = ":root { --accent-indicator: #b3546a; }";
    document.documentElement.dataset.accent = "#b3546a";
    await Promise.resolve(); frame(2000);
    expect(context.fillStyle).toBe("#b3546a");
    sheet.remove();
    delete document.documentElement.dataset.accent;
  });

  // The root glides its accent tokens (tokens.css), so the new accent is not
  // there yet when the launcher marks it: the ring read the old colour at the
  // start of the glide and kept it. It follows the glide frame by frame now,
  // with the pointer at rest, and ends on the new accent.
  it("follows the root's accent glide to the new colour while the pointer rests", async () => {
    const sheet = document.createElement("style");
    sheet.textContent = ":root { --accent-indicator: #0078d4; }";
    document.head.append(sheet);
    const glide = (type: string) => document.documentElement.dispatchEvent(
      Object.assign(new Event(type, { bubbles: true }), { propertyName: "--accent-indicator" }));
    try {
      halo = mountCursorHalo(document.body);
      pointer(document.body, 400, 300); settle();
      expect(callbacks.size).toBe(0);
      document.documentElement.dataset.accent = "#e6098e";
      glide("transitionrun");
      await Promise.resolve(); frame(2100);
      expect(context.fillStyle).toBe("#0078d4");
      sheet.textContent = ":root { --accent-indicator: #7a4090; }";
      frame(2116);
      expect(context.fillStyle).toBe("#7a4090");
      sheet.textContent = ":root { --accent-indicator: #e6098e; }";
      glide("transitionend");
      frame(2133);
      expect(context.fillStyle).toBe("#e6098e");
      settle(2150);
      expect(callbacks.size).toBe(0);
    } finally {
      sheet.remove();
      delete document.documentElement.dataset.accent;
    }
  });

  // The ring is the pointer's own: a spring that chased it trailed 85 px
  // behind a pointer crossing the window at 800 px a second.
  it("keeps the free orbit on a moving pointer instead of trailing it", () => {
    halo = mountCursorHalo(document.body);
    pointer(document.body, 200, 300);
    settle();
    let time = 2000;
    for (let step = 1; step <= 40; step += 1) {
      const x = 200 + step * 20, y = 300 + step * 6;
      pointer(document.body, x, y);
      time += 1000 / 60;
      frame(time);
      const ring = circles.slice(0, 30);
      expect(ring).toHaveLength(30);
      const cx = ring.reduce((sum, point) => sum + point.x, 0) / ring.length;
      const cy = ring.reduce((sum, point) => sum + point.y, 0) / ring.length;
      expect(Math.hypot(cx - x, cy - y)).toBeLessThan(1);
      for (const point of ring) expect(Math.abs(Math.hypot(point.x - x, point.y - y) - 18)).toBeLessThan(3);
    }
  });

  it("uses readable primary ink for the control contour", () => {
    document.documentElement.style.setProperty("--text-primary", "#eee8dc");
    document.documentElement.style.setProperty("--optical-cold", "#cc99ff");
    const { button } = card(); halo = mountCursorHalo(document.body);
    pointer(button, 530, 300); settle();
    expect(context.fillStyle).toBe("#eee8dc");
    document.documentElement.style.removeProperty("--text-primary");
    document.documentElement.style.removeProperty("--optical-cold");
  });
  it("responds to actual pointer events with one center and all thirty visible orbit points", () => {
    halo = mountCursorHalo(document.body);
    expect(halo).not.toBeNull();
    expect(callbacks.size).toBe(0);
    pointer(document.body, 700, 600);
    settle();
    expect(circles).toHaveLength(31);
    const ring = circles.slice(0, 30);
    expect(ring.every((point) => point.alpha > 0.5)).toBe(true);
    expect(
      ring.every(
        (point) => Math.abs(Math.hypot(point.x - 700, point.y - 600) - 18) < 3,
      ),
    ).toBe(true);
    expect(circles[30]).toMatchObject({ x: 700, y: 600 });
  });

  it("springs the same pool onto all four rounded card sides instead of its inner button", () => {
    const { element, button, outline } = card();
    halo = mountCursorHalo(document.body);
    const canvas = document.querySelector("canvas");
    pointer(document.body, 700, 600);
    settle();
    expect(circles).toHaveLength(31);
    const previous = { ...circles[0] };
    pointer(button, 530, 300);
    frame(2000);
    expect(circles.length).toBeGreaterThanOrEqual(12);
    expect(
      Math.hypot(circles[0].x - previous.x, circles[0].y - previous.y),
    ).toBeLessThan(100);
    settle(2017);
    expect(circles.length).toBeGreaterThanOrEqual(12);
    expect(Math.min(...circles.map((point) => point.x))).toBeLessThan(204);
    expect(Math.max(...circles.map((point) => point.x))).toBeGreaterThan(596);
    expect(Math.min(...circles.map((point) => point.y))).toBeLessThan(104);
    expect(Math.max(...circles.map((point) => point.y))).toBeGreaterThan(336);
    expect(document.querySelectorAll("canvas")).toHaveLength(1);
    expect(document.querySelector("canvas")).toBe(canvas);
    expect(element.dataset.haloOwned).toBe("true");
    expect(outline.style.visibility).toBe("hidden");
    expect(element.getAttribute("aria-current")).toBe("true");
    pointer(document.body, 700, 600);
    settle(4017);
    expect(circles).toHaveLength(31);
    expect(element.hasAttribute("data-halo-owned")).toBe(false);
    expect(outline.style.visibility).toBe("visible");
  });

  it.each([6, 60])("covers all four stable card edges within 1100 ms at %d Hz", (hz) => {
    const { element, startedAt } = beginCardMigration();
    const bounds = vi.mocked(element.getBoundingClientRect);
    bounds.mockClear();
    advanceAtRate(startedAt, 1100, hz);
    expectCompleteCardContour(circles);
    expect(bounds).not.toHaveBeenCalled();
    const canvas = document.querySelector("canvas")!;
    expect(canvas.width * canvas.height * 4).toBeLessThanOrEqual(512 * 1024);
  });

  it("keeps the same migration path at 6 Hz and 60 Hz for equal elapsed time", () => {
    const sixty = migrationPath(60);
    const six = migrationPath(6);
    for (const stage of ["middle", "finished"] as const) {
      expect(six[stage]).toHaveLength(CARD_BRACKETS);
      expect(sixty[stage]).toHaveLength(CARD_BRACKETS);
      six[stage].forEach((point, index) => {
        expect(Math.hypot(point.x - sixty[stage][index].x, point.y - sixty[stage][index].y), `${stage} point ${index}`).toBeLessThan(2);
      });
    }
  });

  it("bounds catch-up work after a long visible stall and continues to converge", () => {
    const { element, startedAt } = beginCardMigration();
    const initialDistance = circles.slice(0, 30).reduce((sum, point) => sum + Math.hypot(point.x - 400, point.y - 220), 0) / 30;
    const steps = vi.spyOn(DotField.prototype, "step");
    const bounds = vi.mocked(element.getBoundingClientRect);
    bounds.mockClear();
    frame(startedAt + 10_000);
    expect(steps.mock.calls.length).toBeGreaterThan(0);
    expect(steps.mock.calls.length).toBeLessThanOrEqual(60);
    expect(bounds.mock.calls.length).toBeLessThanOrEqual(2);
    expect(circles.length).toBeGreaterThanOrEqual(12);
    for (const point of circles) {
      expect([point.x, point.y, point.radius, point.alpha].every(Number.isFinite)).toBe(true);
      expect(point.alpha).toBeGreaterThanOrEqual(0);
      expect(point.alpha).toBeLessThanOrEqual(1);
    }
    expect(circles.reduce((sum, point) => sum + Math.hypot(point.x - 400, point.y - 220), 0) / circles.length).toBeLessThan(initialDistance);
    advanceAtRate(startedAt + 10_000, 1100, 60);
    expectCompleteCardContour(circles);
  });

  it("respects opt-out ancestry while retaining the pointer orbit", () => {
    const excluded = document.createElement("div");
    excluded.dataset.noHalo = "";
    excluded.innerHTML = "<button>Excluded</button>";
    document.body.append(excluded);
    halo = mountCursorHalo(document.body);
    const button = excluded.querySelector("button")!;
    box(button, 10, 10, 200, 50);
    pointer(button, 100, 100);
    settle();
    expect(circles).toHaveLength(31);
    expect(
      circles.every((point) => Math.hypot(point.x - 100, point.y - 100) < 20),
    ).toBe(true);
  });

  it("suppresses the pointer pool over chrome that opts out of the cursor halo", () => {
    const header = document.createElement("header");
    header.dataset.noCursorHalo = "";
    const button = document.createElement("button");
    button.textContent = "Search";
    box(button, 10, 10, 200, 44);
    header.append(button);
    document.body.append(header);
    halo = mountCursorHalo(document.body);
    pointer(document.body, 100, 100);
    frame(0);
    pointer(button, 100, 30);
    frame(60);
    frame(200);
    expect(circles.filter(point => point.alpha > 0)).toHaveLength(0);
  });

  it("fades a free orbit once the pointer rests and brings it back on the next move", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      halo = mountCursorHalo(document.body);
      pointer(document.body, 400, 300); settle();
      expect(circles.slice(0, 30).every(point => point.alpha > 0)).toBe(true);
      // Resting: the still ring would read as a loading spinner, so it fades.
      vi.advanceTimersByTime(700);
      expect(callbacks.size).toBe(1);
      settle(3000, 30);
      expect(circles.filter(point => point.alpha > 0)).toHaveLength(0);
      expect(callbacks.size).toBe(0);
      // The next movement brings it straight back.
      pointer(document.body, 410, 300);
      settle(4000, 30);
      expect(circles.slice(0, 30).every(point => point.alpha > 0)).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps the brackets on a control while the pointer rests on it", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const button = document.createElement("button");
      button.textContent = "Launch";
      document.body.append(button);
      box(button, 100, 100, 120, 40);
      halo = mountCursorHalo(document.body);
      pointer(button, 150, 120); settle();
      vi.advanceTimersByTime(700);
      settle(3000, 30);
      expect(circles.some(point => point.alpha > 0)).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("fades the pointer pool over a Lens within 120 ms and keeps it idle while hidden", () => {
    const { label } = lens();
    halo = mountCursorHalo(document.body);
    pointer(document.body, 100, 100);
    frame(0);
    const initialAlpha = circles.map(point => point.alpha);
    pointer(label, 100, 100);
    frame(60);
    expect(circles).toHaveLength(31);
    circles.forEach((point, index) => {
      expect(point.alpha).toBeGreaterThan(0);
      expect(point.alpha).toBeLessThan(initialAlpha[index]);
    });
    expect(callbacks.size).toBe(1);
    frame(120);
    expect(circles.filter(point => point.alpha > 0)).toHaveLength(0);
    expect(callbacks.size).toBe(0);
    const draws = vi.mocked(context.clearRect).mock.calls.length;
    pointer(label, 110, 110);
    pointer(label, 110, 110, "pointerdown");
    frame(1000);
    expect(callbacks.size).toBe(0);
    expect(vi.mocked(context.clearRect).mock.calls.length).toBe(draws);
  });

  it("fades the pointer pool over an unavailable control instead of orbiting over its label", () => {
    const button = document.createElement("button");
    button.innerHTML = "<span>Cancel</span>";
    button.setAttribute("aria-disabled", "true");
    box(button, 10, 10, 200, 50);
    document.body.append(button);
    halo = mountCursorHalo(document.body);
    pointer(document.body, 100, 100);
    frame(0);
    pointer(button.firstElementChild!, 100, 30);
    frame(60);
    frame(200);
    expect(circles.filter(point => point.alpha > 0)).toHaveLength(0);
  });

  it("fades the pool when the control under a resting pointer becomes unavailable", () => {
    const button = document.createElement("button");
    button.textContent = "Launch";
    box(button, 10, 10, 200, 50);
    document.body.append(button);
    halo = mountCursorHalo(document.body);
    pointer(button, 100, 30);
    settle(0, 30);
    expect(circles.some(point => point.alpha > 0)).toBe(true);
    button.setAttribute("aria-disabled", "true");
    return Promise.resolve().then(() => {
      settle(1000, 30);
      expect(circles.filter(point => point.alpha > 0)).toHaveLength(0);
    });
  });

  it("outlines a control that replaces the target under a resting pointer instead of orbiting over it", async () => {
    const launch = document.createElement("button");
    launch.textContent = "Launch";
    box(launch, 100, 100, 200, 50);
    document.body.append(launch);
    halo = mountCursorHalo(document.body);
    pointer(launch, 200, 125);
    settle();
    const cancel = document.createElement("button");
    cancel.innerHTML = "<span>Cancel</span>";
    box(cancel, 100, 100, 200, 50);
    const hit = vi.fn(() => cancel.firstElementChild);
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: hit });
    try {
      launch.replaceWith(cancel);
      await Promise.resolve();
      settle(2000);
      expect(hit).toHaveBeenCalledWith(200, 125);
      expect(circles.length).toBeGreaterThanOrEqual(12);
      expect(Math.min(...circles.map((point) => point.x))).toBeLessThan(110);
      expect(Math.max(...circles.map((point) => point.x))).toBeGreaterThan(290);
    } finally {
      delete (document as { elementFromPoint?: unknown }).elementFromPoint;
    }
  });

  it("fades back after leaving a Lens and reverses an interrupted fade without jumping", () => {
    const { label } = lens();
    halo = mountCursorHalo(document.body);
    pointer(document.body, 100, 100);
    frame(0);
    pointer(label, 100, 100);
    frame(120);
    expect(circles.filter(point => point.alpha > 0)).toHaveLength(0);
    pointer(document.body, 100, 100);
    frame(180);
    expect(circles).toHaveLength(31);
    expect(circles.every(point => point.alpha > 0 && point.alpha < .9)).toBe(true);
    frame(240);
    expect(circles.every(point => point.alpha > .89)).toBe(true);
    expect(callbacks.size).toBe(0);
    pointer(label, 100, 100);
    frame(300);
    const intermediateAlpha = circles[0].alpha;
    expect(intermediateAlpha).toBeGreaterThan(0);
    expect(intermediateAlpha).toBeLessThan(.9);
    pointer(document.body, 100, 100);
    frame(300);
    expect(circles[0].alpha).toBeCloseTo(intermediateAlpha);
    frame(330);
    expect(circles[0].alpha).toBeGreaterThan(intermediateAlpha);
    expect(circles[0].alpha).toBeLessThan(.9);
    frame(420);
    expect(circles.every(point => point.alpha > .89)).toBe(true);
    expect(callbacks.size).toBe(0);
  });

  it("shows keyboard contours above a hidden Lens pointer and restores native focus on handoff", () => {
    const glass = lens();
    const { element, button, outline } = card();
    button.style.outline = "3px solid red";
    button.style.setProperty("--focus-halo-active", "0 0 0 9px red");
    glass.button.style.outline = "2px solid blue";
    const original = button.style.outline;
    const originalHalo = button.style.getPropertyValue("--focus-halo-active");
    const glassOutline = glass.button.style.outline;
    halo = mountCursorHalo(document.body);
    pointer(document.body, 100, 100);
    frame(0);
    pointer(glass.label, 100, 100);
    frame(120);
    expect(circles.filter(point => point.alpha > 0)).toHaveLength(0);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    button.focus();
    expect(outline.style.visibility).toBe("visible");
    frame(136);
    expect(circles.length).toBeGreaterThanOrEqual(12);
    expect(circles.every(point => point.alpha > .8)).toBe(true);
    settle(137);
    expectCompleteCardContour(circles);
    expect(outline.style.visibility).toBe("visible");
    expect(element.getAttribute("aria-current")).toBe("true");
    // The brackets settle on the native ring's corners; the ring and its
    // contrast halo stay, so focus is never drawn as a dotted outline.
    expect(button.style.outline).toBe(original);
    expect(button.style.getPropertyValue("--focus-halo-active")).toBe(originalHalo);
    expect(callbacks.size).toBe(0);
    glass.button.focus();
    const changedAt = now;
    frame(changedAt + 60);
    expect(circles.every(point => point.alpha > 0 && point.alpha < .8)).toBe(true);
    frame(changedAt + 120);
    expect(circles.filter(point => point.alpha > 0)).toHaveLength(0);
    expect(callbacks.size).toBe(0);
    expect(element.hasAttribute("data-halo-owned")).toBe(false);
    expect(outline.style.visibility).toBe("visible");
    expect(button.style.outline).toBe(original);
    expect(button.style.getPropertyValue("--focus-halo-active")).toBe(originalHalo);
    expect(glass.button.style.outline).toBe(glassOutline);
  });

  it("approaches a new pointer position within 300 ms without overshooting it", () => {
    halo = mountCursorHalo(document.body);
    pointer(document.body, 400, 300);
    frame(0);
    const destination = circles.slice(0, 30).map(point => ({ x: point.x + 200, y: point.y + 100 }));
    pointer(document.body, 600, 400);
    for (let elapsed = 1000 / 60; elapsed < 1000; elapsed += 1000 / 60) {
      frame(elapsed);
      circles.slice(0, 30).forEach((point, index) => {
        expect(point.x).toBeLessThanOrEqual(destination[index].x + .01);
        expect(point.y).toBeLessThanOrEqual(destination[index].y + .01);
      });
      if (Math.abs(elapsed - 300) < 1e-6) {
        const distance = circles.slice(0, 30).reduce((sum, point, index) =>
          sum + Math.hypot(point.x - destination[index].x, point.y - destination[index].y), 0) / 30;
        expect(distance).toBeLessThan(15);
      }
    }
  });

  it("absorbs an ordinary operable control even when an aria-hidden icon receives the pointer", () => {
    const button = document.createElement("button");
    button.innerHTML = '<span aria-hidden="true">icon</span>';
    box(button, 100, 100, 200, 50);
    document.body.append(button);
    halo = mountCursorHalo(document.body);
    pointer(button.firstElementChild!, 200, 125);
    settle();
    expect(circles.length).toBeGreaterThanOrEqual(12);
    expect(Math.min(...circles.map((point) => point.x))).toBeLessThan(110);
    expect(Math.max(...circles.map((point) => point.x))).toBeGreaterThan(290);
    expect(Math.min(...circles.map((point) => point.y))).toBeLessThan(105);
    expect(Math.max(...circles.map((point) => point.y))).toBeGreaterThan(145);
  });

  it("can form a keyboard focus contour without a preceding pointer event", () => {
    const { element, button, outline } = card();
    halo = mountCursorHalo(document.body);
    document.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Tab", bubbles: true }),
    );
    button.focus();
    expect(outline.style.visibility).toBe("visible");
    settle();
    expect(circles.length).toBeGreaterThanOrEqual(12);
    expect(element.dataset.haloOwned).toBe("true");
    expect(outline.style.visibility).toBe("visible");
    document.body.tabIndex = -1;
    document.body.focus();
    frame(2100);
    expect(callbacks.size).toBe(0);
    expect(element.hasAttribute("data-halo-owned")).toBe(false);
  });

  it("keeps the keyboard fallback visible when a pointer-owned card receives focus", () => {
    const { element, button, outline } = card();
    halo = mountCursorHalo(document.body);
    pointer(button, 530, 300); settle();
    expect(outline.style.visibility).toBe("hidden");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    button.focus();
    expect(button.matches(":focus-visible")).toBe(true);
    expect(outline.style.visibility).toBe("visible");
    settle(2000);
    expect(circles.length).toBeGreaterThanOrEqual(12);
    expect(callbacks.size).toBe(0);
    pointer(button, 531, 301);
    expect(outline.style.visibility).toBe("visible");
    document.body.tabIndex = -1; document.body.focus();
    pointer(button, 530, 300);
    expect(element.dataset.haloOwned).toBe("true");
    expect(outline.style.visibility).toBe("hidden");
  });

  it("retains point positions while keyboard focus transfers between cards", () => {
    const first = card();
    const second = card();
    box(second.element, 650, 400, 250, 220);
    box(second.button, 660, 410, 100, 40);
    halo = mountCursorHalo(document.body);
    document.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Tab", bubbles: true }),
    );
    first.button.focus();
    settle();
    expect(circles.length).toBeGreaterThanOrEqual(12);
    const previous = { ...circles[0] };
    second.button.focus();
    frame(2000);
    expect(circles.length).toBeGreaterThanOrEqual(12);
    expect(
      Math.hypot(circles[0].x - previous.x, circles[0].y - previous.y),
    ).toBeLessThan(100);
    expect(first.element.hasAttribute("data-halo-owned")).toBe(false);
    expect(second.element.dataset.haloOwned).toBe("true");
  });

  it("keeps the native keyboard outline while the brackets settle and after the halo is disabled", () => {
    const { element, button } = card();
    button.style.outline = "3px solid red";
    const original = button.style.outline;
    halo = mountCursorHalo(document.body);
    document.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Tab", bubbles: true }),
    );
    button.focus();
    settle();
    expect(button.style.outline).toBe(original);
    halo!.setEnabled(false);
    expect(button.style.outline).toBe(original);
    expect(element.hasAttribute("data-halo-owned")).toBe(false);
  });

  it("bursts the current point pool outward on press", () => {
    halo = mountCursorHalo(document.body);
    pointer(document.body, 400, 300);
    settle();
    const radius = () =>
      circles
        .slice(0, 30)
        .reduce(
          (sum, point) => sum + Math.hypot(point.x - 400, point.y - 300),
          0,
        ) / 30;
    const before = radius();
    pointer(document.body, 400, 300, "pointerdown");
    frame(2000);
    expect(radius()).toBeGreaterThan(before + 1);
  });

  it.each(["blur", "hidden", "iframe", "disabled"])(
    "clears pixels, ownership and scheduling on %s",
    (reason) => {
      const { element, button, outline } = card();
      halo = mountCursorHalo(document.body);
      pointer(button, 530, 300);
      settle();
      pointer(button, 530, 300, "pointerdown");
      expect(callbacks.size).toBe(1);
      if (reason === "blur") window.dispatchEvent(new Event("blur"));
      if (reason === "hidden") {
        pageHidden = true;
        document.dispatchEvent(new Event("visibilitychange"));
      }
      if (reason === "iframe") {
        const iframe = document.createElement("iframe");
        document.body.append(iframe);
        pointer(iframe, 500, 400, "pointerover");
      }
      if (reason === "disabled") halo!.setEnabled(false);
      expect(callbacks.size).toBe(0);
      expect(circles).toHaveLength(0);
      expect(element.hasAttribute("data-halo-owned")).toBe(false);
      expect(outline.style.visibility).toBe("visible");
      if (reason === "disabled" || reason === "hidden") {
        pointer(button, 530, 300);
        expect(callbacks.size).toBe(0);
      }
    },
  );

  it.each([
    "(prefers-reduced-motion: reduce)",
    "(prefers-contrast: more)",
    "(forced-colors: active)",
  ])("stops on %s without waiting for another pointer event", (query) => {
    halo = mountCursorHalo(document.body);
    pointer(document.body, 400, 300);
    frame(0);
    pointer(document.body, 500, 400);
    expect(callbacks.size).toBe(1);
    media[query] = true;
    mediaListeners.get(query)?.forEach((listener) => listener());
    expect(callbacks.size).toBe(0);
    pointer(document.body, 500, 400);
    expect(callbacks.size).toBe(0);
    expect(circles).toHaveLength(0);
  });

  it("ignores touch and leaves no canvas on devices without a fine pointer", () => {
    halo = mountCursorHalo(document.body);
    const event = new MouseEvent("pointermove", {
      bubbles: true,
      clientX: 400,
      clientY: 300,
    });
    Object.defineProperty(event, "pointerType", { value: "touch" });
    document.body.dispatchEvent(event);
    expect(callbacks.size).toBe(0);
    halo!.dispose();
    media["(any-pointer: fine)"] = false;
    halo = mountCursorHalo(document.body);
    expect(halo).toBeNull();
    expect(document.querySelector("canvas")).toBeNull();
  });

  it.each([
    ["effects", "lite"],
    ["reducedMotion", "true"],
    ["highContrast", "true"],
  ])(
    "suspends immediately when root policy %s changes to %s",
    async (key, value) => {
      halo = mountCursorHalo(document.body);
      pointer(document.body, 400, 300);
      frame(0);
      pointer(document.body, 500, 400);
      expect(callbacks.size).toBe(1);
      document.documentElement.dataset[key] = value;
      await Promise.resolve();
      expect(callbacks.size).toBe(0);
      expect(circles).toHaveLength(0);
      pointer(document.body, 500, 400);
      expect(callbacks.size).toBe(0);
    },
  );

  it.each(["dialog", "popover"])(
    "keeps native focus and the original card frame inside a %s top layer",
    (kind) => {
      const { element, button, outline } = card();
      const layer = document.createElement(
        kind === "dialog" ? "dialog" : "div",
      );
      if (kind === "dialog") layer.setAttribute("open", "");
      else layer.setAttribute("popover", "auto");
      layer.append(element);
      document.body.append(layer);
      button.style.outline = "3px solid red";
      const original = button.style.outline;
      halo = mountCursorHalo(document.body);
      pointer(button, 530, 300);
      settle();
      document.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Tab", bubbles: true }),
      );
      button.focus();
      settle(2100);
      expect(element.hasAttribute("data-halo-owned")).toBe(false);
      expect(outline.style.visibility).toBe("visible");
      expect(button.style.outline).toBe(original);
      expect(callbacks.size).toBe(0);
      expect(document.querySelectorAll("canvas")).toHaveLength(1);
    },
  );

  it("releases its frame if an active card is moved into a native top layer", async () => {
    const { element, button, outline } = card();
    halo = mountCursorHalo(document.body);
    pointer(button, 530, 300);
    settle();
    expect(element.dataset.haloOwned).toBe("true");
    const layer = document.createElement("dialog");
    layer.open = true;
    layer.append(element);
    document.body.append(layer);
    await Promise.resolve();
    frame(2000);
    expect(element.hasAttribute("data-halo-owned")).toBe(false);
    expect(outline.style.visibility).toBe("visible");
    expect(callbacks.size).toBe(0);
  });

  it("disposes listeners and restores an owned frame so later events cannot restart it", () => {
    const { element, button, outline } = card();
    halo = mountCursorHalo(document.body);
    pointer(button, 530, 300);
    settle();
    expect(element.dataset.haloOwned).toBe("true");
    halo!.dispose();
    expect(document.querySelector("canvas")).toBeNull();
    expect(element.hasAttribute("data-halo-owned")).toBe(false);
    expect(outline.style.visibility).toBe("visible");
    pointer(button, 530, 300);
    window.dispatchEvent(new Event("resize"));
    expect(callbacks.size).toBe(0);
  });

  it("uses accent-indicator for keyboard focus contours while pointer hover keeps primary ink", () => {
    document.documentElement.style.setProperty("--accent-indicator", "#2a7de1");
    document.documentElement.style.setProperty("--text-primary", "#eee8dc");
    const { button } = card();
    halo = mountCursorHalo(document.body);
    pointer(button, 530, 300);
    settle();
    expect(context.fillStyle).toBe("#eee8dc");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    button.focus();
    settle(2000);
    expect(context.fillStyle).toBe("#2a7de1");
    document.documentElement.style.removeProperty("--text-primary");
  });

  it("blocks pointer hover halos on [data-selected] and [aria-current='page'] while keeping keyboard focus contours", () => {
    document.documentElement.style.setProperty("--accent-indicator", "#2a7de1");
    const selectedTab = document.createElement("button");
    selectedTab.setAttribute("data-selected", "");
    box(selectedTab, 100, 120, 120, 38);
    const navPage = document.createElement("button");
    navPage.setAttribute("aria-current", "page");
    box(navPage, 100, 200, 180, 44);
    document.body.append(selectedTab, navPage);
    halo = mountCursorHalo(document.body);

    pointer(selectedTab, 150, 138);
    settle();
    expect(circles).toHaveLength(31);
    expect(document.querySelector("canvas")!.getAttribute("data-halo-state")).toBe("pointer");

    pointer(navPage, 150, 220);
    settle(2000);
    expect(circles).toHaveLength(31);
    expect(document.querySelector("canvas")!.getAttribute("data-halo-state")).toBe("pointer");

    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    selectedTab.focus();
    settle(4000);
    expect(circles.length).toBeGreaterThanOrEqual(12);
    expect(document.querySelector("canvas")!.getAttribute("data-halo-state")).toBe("focus");
    expect(context.fillStyle).toBe("#2a7de1");
  });

  it("follows the new control under a resting pointer without observing its ancestors during resize delivery", () => {
    const observed = new Map<Element, () => void>();
    const nested: Element[] = [];
    let delivering = false;
    vi.stubGlobal("ResizeObserver", class {
      constructor(private readonly callback: () => void) {}
      observe(element: Element) {
        if (delivering) nested.push(element);
        observed.set(element, this.callback);
      }
      disconnect() { observed.clear(); }
      unobserve(element: Element) { observed.delete(element); }
    });
    const row = document.createElement("div");
    const first = document.createElement("button"), second = document.createElement("button");
    row.append(first, second);
    document.body.append(row);
    box(first, 200, 200, 120, 40);
    box(second, 200, 240, 120, 40);
    let under = first;
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => under });
    try {
      halo = mountCursorHalo(document.body);
      pointer(first, 240, 220);
      settle();
      expect(observed.has(first)).toBe(true);
      // A layout change moves another button under the pointer without any input.
      box(first, 200, 160, 120, 40);
      box(second, 200, 200, 120, 40);
      under = second;
      delivering = true;
      observed.get(row)!();
      delivering = false;
      frame(now + 17);
      expect(observed.has(second)).toBe(true);
      expect(observed.has(first)).toBe(false);
      expect(observed.has(document.documentElement)).toBe(true);
      expect(nested).toHaveLength(0);
      settle(now + 17);
      expect(callbacks.size).toBe(0);
    } finally {
      Reflect.deleteProperty(document, "elementFromPoint");
      vi.unstubAllGlobals();
    }
  });

  it("leaves a control that moved away because the card around it grew", () => {
    const observed = new Map<Element, () => void>();
    vi.stubGlobal("ResizeObserver", class {
      constructor(private readonly callback: () => void) {}
      observe(element: Element) { observed.set(element, this.callback); }
      unobserve(element: Element) { observed.delete(element); }
      disconnect() { observed.clear(); }
    });
    const card = document.createElement("div"), button = document.createElement("button");
    box(button, 200, 200, 120, 40);
    card.append(button);
    document.body.append(card);
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: vi.fn(() => card) });
    try {
      halo = mountCursorHalo(document.body);
      pointer(button, 240, 220);
      settle();
      expect(document.querySelector("canvas")!.getAttribute("data-halo-state")).toBe("target");
      // The button keeps its size; only its card is taller.
      box(button, 200, 320, 120, 40);
      observed.get(card)?.();
      settle(2000);
      expect(document.querySelector("canvas")!.getAttribute("data-halo-state")).toBe("pointer");
    } finally {
      Reflect.deleteProperty(document, "elementFromPoint");
      vi.unstubAllGlobals();
    }
  });

  it("re-resolves the pointer target via elementFromPoint on scroll", () => {
    const button = document.createElement("button");
    box(button, 200, 200, 120, 40);
    document.body.append(button);
    const elementFromPoint = vi.fn(() => document.body);
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: elementFromPoint });
    try {
      halo = mountCursorHalo(document.body);
      pointer(button, 240, 220);
      settle();
      expect(circles.length).toBeGreaterThanOrEqual(12);
      document.dispatchEvent(new Event("scroll"));
      expect(elementFromPoint).toHaveBeenCalledWith(240, 220);
      settle(2000);
      expect(circles).toHaveLength(31);
      expect(document.querySelector("canvas")!.getAttribute("data-halo-state")).toBe("pointer");
    } finally {
      Reflect.deleteProperty(document, "elementFromPoint");
    }
  });

  it("clips .vx-app-main halos to the scroll container and releases targets scrolled above it", () => {
    const main = document.createElement("main");
    main.className = "vx-app-main";
    box(main, 0, 82, 1050, 638);
    const button = document.createElement("button");
    box(button, 120, 74, 140, 38);
    main.append(button);
    document.body.append(main);
    halo = mountCursorHalo(document.body);

    pointer(button, 180, 96);
    settle();
    expect(context.save).toHaveBeenCalled();
    // The clip is the main area in the bitmap's own coordinates; the bitmap now
    // starts DOT_MARGIN (6) further out so trailing dots are never cut.
    expect(context.rect).toHaveBeenCalledWith(-107, 21, 1050, 638);
    expect(context.clip).toHaveBeenCalled();
    expect(context.restore).toHaveBeenCalled();
    expect(circles.length).toBeGreaterThanOrEqual(12);

    box(button, 120, 10, 140, 38);
    document.dispatchEvent(new Event("scroll"));
    settle(2000);
    expect(circles).toHaveLength(31);
    expect(document.querySelector("canvas")!.getAttribute("data-halo-state")).toBe("pointer");
  });

  it("refreshes a detached pointer element and suppresses the orbit halo over non-button preparing console regions", () => {
    const root = document.createElement("div");
    root.className = "vx-launch-console";
    root.dataset.state = "idle";
    const actions = document.createElement("div");
    actions.className = "vx-launch-console__actions";
    const launchBtn = document.createElement("button");
    box(launchBtn, 100, 500, 294, 56);
    actions.append(launchBtn);
    root.append(actions);
    document.body.append(root);

    let underPointer: Element = launchBtn;
    const elementFromPoint = vi.fn(() => underPointer);
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: elementFromPoint });
    try {
      halo = mountCursorHalo(document.body);
      pointer(launchBtn, 170, 528);
      settle();
      expect(document.querySelector("canvas")!.getAttribute("data-halo-state")).toBe("target");

      root.dataset.state = "preparing";
      launchBtn.remove();
      const preparing = document.createElement("div");
      preparing.className = "vx-launch-console__preparing";
      const cancelBtn = document.createElement("button");
      box(cancelBtn, 360, 512, 32, 32);
      preparing.append(cancelBtn);
      actions.append(preparing);
      underPointer = actions;

      // A click/press schedules tick without another pointermove; halo refreshes via elementFromPoint and hides.
      const pressEv = new MouseEvent("pointerdown", { bubbles: true, clientX: 170, clientY: 528 });
      Object.assign(pressEv, { pointerType: "mouse" });
      actions.dispatchEvent(pressEv);
      settle(2000);
      expect(elementFromPoint).toHaveBeenCalledWith(170, 528);
      expect(document.querySelector("canvas")!.getAttribute("data-halo-state")).toBe("lens");

      pointer(cancelBtn, 376, 528);
      settle(4000);
      expect(document.querySelector("canvas")!.getAttribute("data-halo-state")).toBe("target");
    } finally {
      Reflect.deleteProperty(document, "elementFromPoint");
    }
  });
});
