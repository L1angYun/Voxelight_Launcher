// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CardGlow, useCardGlowContainer } from "./CardGlow";

let container: HTMLDivElement;
let root: Root;
let frames: Map<number, FrameRequestCallback>;
let cancelledFrames: number[];
let nextFrameId: number;

function Fixture({ count = 50, enabled = true }: { count?: number; enabled?: boolean }) {
  const listRef = useRef<HTMLDivElement>(null);
  useCardGlowContainer(listRef, enabled);
  return (
    <div data-testid="list" ref={listRef}>
      {Array.from({ length: count }, (_, index) => (
        <article key={index} data-card-glow-host data-testid={`card-${index}`}>
          <span data-testid={`content-${index}`}>Card {index}</span>
          <CardGlow />
        </article>
      ))}
    </div>
  );
}

function dispatchPointer(
  target: EventTarget,
  type: "pointermove" | "pointerleave",
  init: { clientX?: number; clientY?: number; pointerType?: string } = {},
) {
  const PointerCtor = typeof PointerEvent !== "undefined" ? PointerEvent : MouseEvent;
  const event = new PointerCtor(type, {
    bubbles: true,
    clientX: init.clientX ?? 0,
    clientY: init.clientY ?? 0,
  });
  if (init.pointerType !== undefined) {
    Object.defineProperty(event, "pointerType", { value: init.pointerType });
  }
  target.dispatchEvent(event);
}

function setRect(element: HTMLElement, left: number, top = 50) {
  element.getBoundingClientRect = () => ({
    left, top, right: left + 200, bottom: top + 120, width: 200, height: 120, x: left, y: top,
    toJSON: () => ({}),
  });
}

function flushFrames() {
  const callbacks = [...frames.values()];
  frames.clear();
  for (const callback of callbacks) callback(0);
}

describe("CardGlow", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    frames = new Map();
    cancelledFrames = [];
    nextFrameId = 1;
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
      const id = nextFrameId++;
      frames.set(id, callback);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      cancelledFrames.push(id);
      frames.delete(id);
    });
    document.documentElement.dataset.effects = "full";
    document.documentElement.dataset.reducedMotion = "false";
    delete document.documentElement.dataset.reducedTransparency;
    delete document.documentElement.dataset.highContrast;
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    delete document.documentElement.dataset.effects;
    delete document.documentElement.dataset.reducedMotion;
    delete document.documentElement.dataset.reducedTransparency;
    delete document.documentElement.dataset.highContrast;
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("renders a passive glow layer with no listeners of its own", async () => {
    await act(async () => {
      root.render(<CardGlow />);
    });
    const glow = container.querySelector<HTMLElement>(".vx-card-glow")!;
    expect(glow).not.toBeNull();
    expect(glow.getAttribute("aria-hidden")).toBe("true");
    expect(glow.dataset.active).toBe("false");

    const add = vi.spyOn(glow, "addEventListener");
    await act(async () => {
      dispatchPointer(glow, "pointermove", { clientX: 20, clientY: 20, pointerType: "mouse" });
    });
    expect(add).not.toHaveBeenCalled();
    expect(glow.dataset.active).toBe("false");
  });

  it("binds one passive container listener for 50 cards and writes only the hovered glow", async () => {
    const treeAdd = vi.spyOn(EventTarget.prototype, "addEventListener");
    const treeRemove = vi.spyOn(EventTarget.prototype, "removeEventListener");
    const callsOn = (spy: { mock: { calls: unknown[][]; contexts: unknown[] } }, target: EventTarget) => spy.mock.calls.filter((call, index) =>
      spy.mock.contexts[index] === target
      && ((call[0] as string) === "pointermove" || (call[0] as string) === "pointerleave"));

    await act(async () => {
      root.render(<Fixture enabled={false} />);
    });
    const list = container.querySelector<HTMLElement>('[data-testid="list"]')!;
    expect(callsOn(treeAdd, list)).toHaveLength(0);

    await act(async () => {
      root.render(<Fixture enabled />);
    });
    const pointerCalls = callsOn(treeAdd, list);
    expect(pointerCalls).toHaveLength(2);
    expect(pointerCalls.map(([type]) => type)).toEqual(["pointermove", "pointerleave"]);
    expect(pointerCalls.every(([, , options]) => (options as AddEventListenerOptions | undefined)?.passive === true)).toBe(true);

    const cards = [...container.querySelectorAll<HTMLElement>("[data-card-glow-host]")];
    expect(cards).toHaveLength(50);
    expect(cards.every(card => card.querySelector(":scope > .vx-card-glow") !== null)).toBe(true);
    expect(cards.some(card => callsOn(treeAdd, card).length > 0)).toBe(false);
    const first = cards[0];
    const second = cards[1];
    const firstGlow = first.querySelector<HTMLElement>(":scope > .vx-card-glow")!;
    const secondGlow = second.querySelector<HTMLElement>(":scope > .vx-card-glow")!;
    setRect(first, 100, 50);
    setRect(second, 400, 50);

    const rect = vi.spyOn(first, "getBoundingClientRect");
    const callsBefore = treeAdd.mock.calls.length;
    await act(async () => {
      dispatchPointer(first.querySelector('[data-testid="content-0"]')!, "pointermove",
        { clientX: 164, clientY: 92, pointerType: "mouse" });
    });
    expect(rect).toHaveBeenCalledTimes(1);
    expect(treeAdd.mock.contexts.slice(callsBefore)).not.toContain(first);
    expect(frames.size).toBe(1);

    // Further movement inside the same card never re-reads layout or queues a second frame.
    await act(async () => {
      dispatchPointer(first, "pointermove", { clientX: 180, clientY: 100, pointerType: "mouse" });
    });
    expect(rect).toHaveBeenCalledTimes(1);
    expect(frames.size).toBe(1);
    await act(async () => flushFrames());
    expect(firstGlow.dataset.active).toBe("true");
    expect(firstGlow.style.getPropertyValue("--vx-card-glow-x")).toBe("80px");
    expect(firstGlow.style.getPropertyValue("--vx-card-glow-y")).toBe("50px");

    // Moving to another card extinguishes the old one immediately.
    await act(async () => {
      dispatchPointer(second, "pointermove", { clientX: 412, clientY: 66, pointerType: "mouse" });
    });
    expect(firstGlow.dataset.active).toBe("false");
    expect(secondGlow.dataset.active).toBe("false");
    await act(async () => flushFrames());
    expect(secondGlow.dataset.active).toBe("true");
    expect(secondGlow.style.getPropertyValue("--vx-card-glow-x")).toBe("12px");
    expect(secondGlow.style.getPropertyValue("--vx-card-glow-y")).toBe("16px");

    // No host, container or global inline style is polluted.
    expect(first.style.getPropertyValue("--vx-card-glow-x")).toBe("");
    expect(list.style.getPropertyValue("--vx-card-glow-x")).toBe("");
    expect(document.documentElement.style.getPropertyValue("--vx-card-glow-x")).toBe("");

    await act(async () => {
      dispatchPointer(list, "pointerleave");
    });
    expect(secondGlow.dataset.active).toBe("false");

    await act(async () => {
      root.render(<Fixture enabled={false} />);
    });
    expect(callsOn(treeRemove, list)).toHaveLength(2);
    treeAdd.mockRestore();
    treeRemove.mockRestore();
  });

  it("binds zero listeners when disabled or on a coarse pointer", async () => {
    const add = vi.spyOn(EventTarget.prototype, "addEventListener");
    await act(async () => {
      root.render(<Fixture enabled={false} />);
    });
    const list = container.querySelector<HTMLElement>('[data-testid="list"]')!;
    const callsOnList = () => add.mock.calls.filter((call, index) =>
      add.mock.contexts[index] === list
      && (call[0] === "pointermove" || call[0] === "pointerleave"));
    expect(callsOnList()).toHaveLength(0);

    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: query === "(hover: none), (pointer: coarse)",
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));
    await act(async () => {
      root.render(<Fixture enabled />);
    });
    expect(callsOnList()).toHaveLength(0);
    add.mockRestore();
  });

  it("cancels a pending frame and removes both listeners on unmount", async () => {
    await act(async () => {
      root.render(<Fixture count={1} enabled />);
    });
    const list = container.querySelector<HTMLElement>('[data-testid="list"]')!;
    const card = container.querySelector<HTMLElement>('[data-card-glow-host]')!;
    const glow = card.querySelector<HTMLElement>(".vx-card-glow")!;
    setRect(card, 0, 0);
    const remove = vi.spyOn(list, "removeEventListener");
    await act(async () => {
      dispatchPointer(card, "pointermove", { clientX: 12, clientY: 12, pointerType: "mouse" });
    });
    expect(frames.size).toBe(1);

    await act(async () => {
      root.unmount();
    });
    expect(cancelledFrames.length).toBeGreaterThan(0);
    expect(glow.dataset.active).toBe("false");
    expect(remove.mock.calls.filter(([type]) => type === "pointermove" || type === "pointerleave")).toHaveLength(2);

    // The shared afterEach unmount is a no-op on an already unmounted root.
    root = createRoot(container);
    await act(async () => {
      root.render(<span />);
    });
  });

  it("lights the frame and washes the row without any pattern behind the text", () => {
    const css = readFileSync("src/components/ui/card-glow.css", "utf8");
    // No texture: a repeating dot field behind body text cost reading (owner, 2026-12-11).
    expect(css).not.toMatch(/background-size|lattice-pitch|repeating-/);
    expect(css).toMatch(/240px circle at var\(--vx-card-glow-x/);
    expect(css).toMatch(/color-mix\(in oklab, var\(--accent-soft\) 55%, transparent\)/);
    // The ring runs on the hover frame's outline band, lit in the accent ink.
    expect(css).toMatch(/--card-glow-reach:\s*calc\(var\(--lattice-host-border, 1px\) \+ var\(--lattice-outset\) \+ 1px\)/);
    expect(css).toMatch(/\.vx-card-glow::after\s*\{[^}]*inset:\s*calc\(-1 \* var\(--card-glow-reach\)\)/);
    expect(css).toMatch(/var\(--accent-ink\),\s*transparent 78%/);
    expect(css).toMatch(/mask-composite:\s*xor/);
    // The ring's radius is the outline's outer curve, which equals the 16 step.
    const tokens = readFileSync("src/design/tokens.css", "utf8");
    const px = (name: string) => Number(tokens.match(new RegExp(`${name}:\\s*(\\d+)px;`))![1]);
    expect(px("--radius-md") + px("--lattice-outset") + 1).toBe(px("--radius-lg"));
    expect(css).toMatch(/\.vx-card-glow::after\s*\{[^}]*border-radius:\s*var\(--radius-lg\)/);
    expect(css).toMatch(/\*:not\(\.vx-card-glow\):not\(\.vx-lattice-frame\)[^{]*\{[^}]*z-index:\s*1/);
    expect(css).not.toContain('data-motion="static"');
    for (const state of [
      '[data-effects="lite"]',
      '[data-reduced-motion="true"]',
      '[data-reduced-transparency="true"]',
      '[data-high-contrast="true"]',
    ]) {
      expect(css).toContain(`${state} .vx-card-glow`);
    }
  });
});
