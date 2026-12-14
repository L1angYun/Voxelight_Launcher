// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MOTION, type MotionTier } from "../../design/motion";
import { SectionPanel } from "./SectionPanel";

const motion = vi.hoisted(() => ({ tier: "full" as MotionTier }));
vi.mock("../../design/useMotionTier", () => ({ useMotionTier: () => ({ tier: motion.tier, sceneStatic: false }) }));

const ORDER = ["a", "b", "c"];
const exitMs = MOTION.duration.exit * 1000;
let container: HTMLDivElement;
let root: Root;
let select: (key: string) => void;
let runs: { node: Element; frames: Record<string, string | number>[]; cancel: ReturnType<typeof vi.fn> }[];
const arrived = vi.fn();
const heights: Record<string, number> = { a: 400, b: 160, c: 400 };

function Sections({ order = true, axis, boxed, rows }: { order?: boolean; axis?: "x" | "y"; boxed?: boolean; rows?: boolean }) {
  const [key, setKey] = useState("a");
  select = setKey;
  return <SectionPanel selectionKey={key} order={order ? ORDER.indexOf(key) : undefined} axis={axis} boxed={boxed} rows={rows} onArrive={arrived} id={`panel-${key}`}>
    <input aria-label={key} defaultValue={key} />
  </SectionPanel>;
}
const panels = () => [...container.querySelectorAll<HTMLElement>(".vx-section-panel")];
const panel = () => panels()[0];
const choose = (key: string) => act(() => select(key));
const pass = (ms: number) => act(() => { vi.advanceTimersByTime(ms); });

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.useFakeTimers();
  motion.tier = "full";
  runs = [];
  arrived.mockClear();
  Element.prototype.animate = function animate(this: Element, frames: never) {
    const run = { node: this, frames, cancel: vi.fn() };
    runs.push(run);
    return { cancel: run.cancel, finished: new Promise(() => {}), addEventListener() {} } as unknown as Animation;
  };
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function rect(this: HTMLElement) {
    return { height: heights[this.id.replace("panel-", "")] ?? 0 } as DOMRect;
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  delete (Element.prototype as { animate?: unknown }).animate;
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("SectionPanel", () => {
  it("fades the old section out before the new one slides in from its side", () => {
    act(() => root.render(<Sections boxed />));
    expect(runs, "nothing moves on the first mount").toHaveLength(0);
    choose("b");
    expect(panels()).toHaveLength(1);
    expect(panel().id).toBe("panel-a");
    expect(panel().hasAttribute("inert"), "a leaving section takes no clicks").toBe(true);
    expect(runs).toHaveLength(1);
    expect(runs[0].frames.at(-1)).toEqual({ opacity: 0, transform: `translate(${-MOTION.page.exitOffset}px, 0px)` });
    expect(arrived).not.toHaveBeenCalled();

    pass(exitMs);
    expect(panels()).toHaveLength(1);
    expect(panel().id).toBe("panel-b");
    expect(panel().hasAttribute("inert")).toBe(false);
    expect(container.querySelector("input")!.value).toBe("b");
    expect(arrived).toHaveBeenCalledTimes(1);
    const [enter, height] = runs.slice(1);
    expect(enter.frames).toEqual([{ opacity: 0, transform: `translate(${MOTION.page.enterOffset}px, 0px)` }, { opacity: 1, transform: "translate(0px, 0px)" }]);
    expect(height.frames.map((frame) => frame.height)).toEqual(["400px", "160px"]);
  });

  it("comes from the other side on the way back, and from below along a vertical rail", () => {
    act(() => root.render(<Sections axis="y" />));
    choose("b");
    pass(exitMs);
    expect(runs[1].frames[0].transform).toBe(`translate(0px, ${MOTION.page.enterOffset}px)`);
    runs = [];
    choose("a");
    pass(exitMs);
    expect(runs[1].frames[0].transform).toBe(`translate(0px, ${-MOTION.page.enterOffset}px)`);
  });

  it.each([["between sections of the same height", true, "c"], ["without a box around the sections", false, "b"]])("keeps the height still %s", (_name, boxed, key) => {
    act(() => root.render(<Sections boxed={boxed} />));
    choose(key);
    pass(exitMs);
    expect(panel().id).toBe(`panel-${key}`);
    expect(runs.some((run) => "height" in run.frames[0])).toBe(false);
  });

  it("leaves the arrival to rows that come in one by one", () => {
    act(() => root.render(<Sections axis="y" rows />));
    choose("b");
    expect(runs, "the old rows still fade out").toHaveLength(1);
    pass(exitMs);
    expect(panel().id).toBe("panel-b");
    expect(runs).toHaveLength(1);
  });

  it("goes straight to the last choice, and stays when the choice returns", () => {
    act(() => root.render(<Sections />));
    const first = panel();
    choose("b");
    pass(exitMs / 2);
    choose("c");
    pass(exitMs / 2);
    expect(panel().id, "a second press does not wait longer").toBe("panel-c");

    choose("a");
    pass(exitMs);
    const back = panel();
    expect(back).not.toBe(first);
    back.querySelector("input")!.value = "typed";
    choose("b");
    const leaving = runs.at(-1)!;
    choose("a");
    expect(panel()).toBe(back);
    expect(back.hasAttribute("inert")).toBe(false);
    expect(leaving.cancel).toHaveBeenCalled();
    pass(exitMs * 2);
    expect(panel().querySelector("input")!.value).toBe("typed");
  });

  it("fades from how it looks, not from where another fade is going", () => {
    act(() => root.render(<Sections />));
    panel().style.opacity = "0.6";
    choose("b");
    expect(runs[0].frames[0].opacity).toBe("0.6");
    expect(runs[0].frames.at(-1)!.opacity).toBe(0);
  });

  it("goes on from the height it has when the next section is chosen while it still changes", () => {
    act(() => root.render(<Sections boxed />));
    choose("b");
    pass(exitMs);
    heights.b = 300;
    choose("c");
    heights.b = 220;
    pass(exitMs);
    expect(panel().id).toBe("panel-c");
    expect(runs.at(-1)!.frames.map((frame) => frame.height)).toEqual(["220px", "400px"]);
    heights.b = 160;
  });

  it("shows the whole section at once when the host drops the box", () => {
    act(() => root.render(<Sections boxed />));
    choose("b");
    pass(exitMs);
    const [enter, height] = runs.slice(1);
    act(() => root.render(<Sections boxed={false} />));
    expect(height.cancel, "nothing clips what the host looks for").toHaveBeenCalled();
    expect(enter.cancel).not.toHaveBeenCalled();
  });

  it("stops what still moves when motion is turned off", () => {
    act(() => root.render(<Sections boxed />));
    choose("b");
    pass(exitMs);
    const [enter, height] = runs.slice(1);
    expect(enter.cancel).not.toHaveBeenCalled();
    motion.tier = "none";
    act(() => root.render(<Sections boxed />));
    expect(enter.cancel).toHaveBeenCalled();
    expect(height.cancel).toHaveBeenCalled();
  });

  it.each<[string, MotionTier, boolean]>([["in Lite", "fade", true], ["with reduced motion", "none", true], ["for sections without an order", "full", false]])(
    "changes at once %s", (_name, tier, order) => {
      motion.tier = tier;
      act(() => root.render(<Sections order={order} />));
      choose("b");
      expect(panel().id).toBe("panel-b");
      expect(panel().hasAttribute("inert")).toBe(false);
      expect(runs).toHaveLength(0);
      expect(arrived).toHaveBeenCalledTimes(1);
    });
});
