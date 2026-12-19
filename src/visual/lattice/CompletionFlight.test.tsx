// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse } from "postcss";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MOTION } from "../../design/motion";
import {
  CompletionFlight,
  computeFlightVector,
  detectNewlyCompleted,
} from "./CompletionFlight";

let container: HTMLDivElement;
let fixture: HTMLDivElement;
let root: Root;

function mockRect(element: Element, left: number, top: number, width = 100, height = 40) {
  Object.defineProperty(element, "getBoundingClientRect", {
    configurable: true,
    value: () => ({
      left,
      top,
      right: left + width,
      bottom: top + height,
      width,
      height,
      x: left,
      y: top,
      toJSON() {
        return this;
      },
    }),
  });
}

describe("CompletionFlight", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    fixture = document.createElement("div");
    container = document.createElement("div");
    document.body.append(fixture, container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    fixture.remove();
    container.remove();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("computes flight vectors and filters trivial distances", () => {
    expect(computeFlightVector({ x: 100, y: 200 }, { x: 102, y: 202 })).toBeNull();
    expect(computeFlightVector({ x: Number.NaN, y: 200 }, { x: 10, y: 20 })).toBeNull();

    const vec = computeFlightVector({ x: 400, y: 400 }, { x: 100, y: 40 });
    expect(vec).not.toBeNull();
    expect(vec!.dx).toBe(-300);
    expect(vec!.dy).toBe(-360);
    expect(vec!.arc).toBeLessThan(0);
    expect(vec!.arc).toBeGreaterThanOrEqual(-56);
  });

  it("detects only running/queued to completed transitions", () => {
    const prev = new Map<string, string>([
      ["a", "running"],
      ["b", "queued"],
      ["c", "completed"],
      ["d", "paused"],
      ["f", "running"],
      ["g", "running"],
    ]);
    expect(
      detectNewlyCompleted(prev, [
        { id: "a", kind: "install", status: "completed" },
        { id: "b", kind: "install", status: "completed" },
        { id: "c", kind: "install", status: "completed" },
        { id: "d", kind: "install", status: "completed" },
        { id: "e", kind: "install", status: "completed" },
        { id: "f", kind: "install", status: "failed" },
        { id: "g", kind: "install", status: "cancelled" },
      ]),
    ).toEqual(["a", "b"]);
  });

  it("spawns up to 3 20x20 voxel comets with trailing afterimages, notifies arrival at 380ms, and cleans up on animationend", async () => {
    vi.useFakeTimers();
    const onArrive = vi.fn();
    const target = document.createElement("button");
    target.setAttribute("data-page", "library");
    mockRect(target, 40, 20, 80, 32);
    fixture.append(target);

    for (const [index, id] of ["t1", "t2", "t3", "t4"].entries()) {
      const row = document.createElement("article");
      row.setAttribute("data-task-id", id);
      mockRect(row, 200, 120 + index * 60, 400, 50);
      fixture.append(row);
    }

    const initialItems = [
      { id: "t1", kind: "install", status: "running" },
      { id: "t2", kind: "install", status: "running" },
      { id: "t3", kind: "install", status: "queued" },
      { id: "t4", kind: "install", status: "running" },
    ];
    await act(async () => {
      root.render(createElement(CompletionFlight, { items: initialItems, enabled: true, onArrive }));
    });
    expect(container.querySelectorAll(".vx-completion-flight")).toHaveLength(0);

    await act(async () => {
      root.render(
        createElement(CompletionFlight, {
          items: initialItems.map((item) => ({ ...item, status: "completed" })),
          enabled: true,
          onArrive,
        }),
      );
    });

    const flights = [...container.querySelectorAll<HTMLElement>(".vx-completion-flight")];
    expect(flights).toHaveLength(3);
    const headSvg = flights[0].querySelector(".vx-completion-flight__head svg");
    expect(headSvg?.getAttribute("width")).toBe("20");
    expect(headSvg?.getAttribute("height")).toBe("20");
    expect(flights[0].querySelectorAll(".vx-completion-flight__trail")).toHaveLength(2);

    await act(async () => { vi.advanceTimersByTime(MOTION.flightMs - 41); });
    expect(onArrive).not.toHaveBeenCalled();
    await act(async () => { vi.advanceTimersByTime(1); });
    expect(onArrive).toHaveBeenCalledTimes(3);

    const head = flights[0].querySelector<HTMLElement>(".vx-completion-flight__head")!;
    await act(async () => {
      head.dispatchEvent(new Event("animationend", { bubbles: true }));
      head.dispatchEvent(new Event("webkitAnimationEnd", { bubbles: true }));
    });
    expect(container.querySelectorAll(".vx-completion-flight")).toHaveLength(2);
  });

  it("anchors its arrival and cleanup timers after the flight is in the document", async () => {
    vi.useFakeTimers();
    const target = document.createElement("button");
    target.setAttribute("data-page", "library");
    mockRect(target, 40, 20, 80, 32);
    fixture.append(target);
    const row = document.createElement("article");
    row.setAttribute("data-task-id", "t1");
    mockRect(row, 200, 120, 400, 50);
    fixture.append(row);
    const initialItems = [{ id: "t1", kind: "install", status: "running" }];
    await act(async () => {
      root.render(createElement(CompletionFlight, { items: initialItems, enabled: true }));
    });
    const scheduled: { delay: number; flights: number }[] = [];
    const fakeSetTimeout = globalThis.setTimeout;
    globalThis.setTimeout = ((handler: TimerHandler, delay?: number, ...args: unknown[]) => {
      const ms = Number(delay ?? 0);
      if (ms === MOTION.flightMs - 40 || ms === MOTION.flightMs + 120) {
        scheduled.push({ delay: ms, flights: container.querySelectorAll(".vx-completion-flight").length });
      }
      return fakeSetTimeout(handler, delay, ...args);
    }) as typeof setTimeout;
    try {
      await act(async () => {
        root.render(createElement(CompletionFlight, {
          items: [{ ...initialItems[0], status: "completed" }],
          enabled: true,
        }));
      });
    } finally {
      globalThis.setTimeout = fakeSetTimeout;
    }
    expect(scheduled.map(({ delay }) => delay).sort((a, b) => a - b)).toEqual([MOTION.flightMs - 40, MOTION.flightMs + 120]);
    expect(scheduled.every(({ flights }) => flights === 1), `scheduled before the flight was committed: ${JSON.stringify(scheduled)}`).toBe(true);
  });

  it("still lands a flight's arrival, once, when it is turned off or taken away before it lands", async () => {
    vi.useFakeTimers();
    const target = document.createElement("button");
    target.setAttribute("data-page", "library");
    mockRect(target, 40, 20, 80, 32);
    fixture.append(target);
    for (const [index, id] of ["t1", "t2"].entries()) {
      const row = document.createElement("article");
      row.setAttribute("data-task-id", id);
      mockRect(row, 200, 120 + index * 60, 400, 50);
      fixture.append(row);
    }
    const running = [
      { id: "t1", kind: "install", status: "running" },
      { id: "t2", kind: "install", status: "running" },
    ];
    const completed = running.map((item) => ({ ...item, status: "completed" }));

    // Turned off on the way, as the top bar's flight is when Downloads opens.
    const turnedOff = vi.fn();
    await act(async () => { root.render(createElement(CompletionFlight, { items: running, enabled: true, onArrive: turnedOff })); });
    await act(async () => { root.render(createElement(CompletionFlight, { items: completed, enabled: true, onArrive: turnedOff })); });
    expect(container.querySelectorAll(".vx-completion-flight")).toHaveLength(2);
    await act(async () => { vi.advanceTimersByTime(100); });
    await act(async () => { root.render(createElement(CompletionFlight, { items: completed, enabled: false, onArrive: turnedOff })); });
    await act(async () => { vi.advanceTimersByTime(MOTION.flightMs * 2); });
    expect(turnedOff).toHaveBeenCalledOnce();

    // Taken away on the way, as the Downloads page's flight is when another page opens.
    const takenAway = vi.fn();
    await act(async () => { root.render(createElement(CompletionFlight, { key: "again", items: running, enabled: true, onArrive: takenAway })); });
    await act(async () => { root.render(createElement(CompletionFlight, { key: "again", items: completed, enabled: true, onArrive: takenAway })); });
    await act(async () => { vi.advanceTimersByTime(100); });
    await act(async () => { root.render(null); });
    await act(async () => { vi.advanceTimersByTime(MOTION.flightMs * 2); });
    expect(takenAway).toHaveBeenCalledOnce();
    expect(turnedOff).toHaveBeenCalledOnce();
  });

  it("never calls getBoundingClientRect during progress ticks on unchanged active task IDs", async () => {
    const target = document.createElement("button");
    target.setAttribute("data-page", "library");
    const targetSpy = vi.fn(() => ({
      left: 40, top: 20, right: 120, bottom: 52, width: 80, height: 32, x: 40, y: 20, toJSON() { return this; },
    }));
    Object.defineProperty(target, "getBoundingClientRect", { configurable: true, value: targetSpy });
    fixture.append(target);

    const row = document.createElement("article");
    row.setAttribute("data-task-id", "t1");
    const rowSpy = vi.fn(() => ({
      left: 200, top: 180, right: 600, bottom: 230, width: 400, height: 50, x: 200, y: 180, toJSON() { return this; },
    }));
    Object.defineProperty(row, "getBoundingClientRect", { configurable: true, value: rowSpy });
    fixture.append(row);

    await act(async () => {
      root.render(createElement(CompletionFlight, { items: [{ id: "t1", kind: "install", status: "running" }], enabled: true }));
    });
    expect(targetSpy).toHaveBeenCalledTimes(0);
    rowSpy.mockClear();

    // Re-render with same active task IDs (simulating frequent byte progress updates).
    for (let i = 0; i < 5; i++) {
      await act(async () => {
        root.render(createElement(CompletionFlight, { items: [{ id: "t1", kind: "install", status: "running" }], enabled: true }));
      });
    }
    expect(rowSpy).not.toHaveBeenCalled();
    expect(targetSpy).not.toHaveBeenCalled();

    // Completion reads target center exactly once.
    await act(async () => {
      root.render(createElement(CompletionFlight, { items: [{ id: "t1", kind: "install", status: "completed" }], enabled: true }));
    });
    expect(targetSpy).toHaveBeenCalledTimes(1);
    expect(rowSpy).toHaveBeenCalledTimes(1);
  });

  it("uses the indicator as the fallback origin and ignores failure, cancellation, and initial history", async () => {
    vi.useFakeTimers();
    const onArrive = vi.fn();
    const indicator = document.createElement("button");
    indicator.dataset.layer = "downloads";
    mockRect(indicator, 900, 19, 44, 44);
    const target = document.createElement("button");
    target.dataset.page = "library";
    mockRect(target, 320, 19, 92, 44);
    fixture.append(indicator, target);
    const items = [
      { id: "success", kind: "install", status: "queued" }, { id: "failure", kind: "install", status: "running" },
      { id: "cancel", kind: "install", status: "running" }, { id: "history", kind: "install", status: "completed" },
    ];
    const render = (snapshot: typeof items) => act(async () => {
      root.render(<CompletionFlight items={snapshot} fallbackOriginSelector='[data-layer="downloads"]' onArrive={onArrive} />);
    });
    await render(items);
    expect(container.querySelectorAll(".vx-completion-flight")).toHaveLength(0);
    await render(items.map(item => ({ ...item, status: item.id === "failure" ? "failed" : item.id === "cancel" ? "cancelled" : "completed" })));
    const flights = container.querySelectorAll<HTMLElement>(".vx-completion-flight");
    expect(flights).toHaveLength(1);
    expect(flights[0].style.getPropertyValue("--flight-x")).toBe("922px");
    expect(flights[0].style.getPropertyValue("--flight-y")).toBe("41px");
    await act(async () => vi.advanceTimersByTime(380));
    expect(onArrive).toHaveBeenCalledOnce();
  });

  it("renders nothing when disabled and keeps completion-flight.css free of @layer visual or static selectors", async () => {
    const target = document.createElement("button");
    target.setAttribute("data-page", "library");
    mockRect(target, 40, 20, 80, 32);
    fixture.append(target);

    const row = document.createElement("article");
    row.setAttribute("data-task-id", "t1");
    mockRect(row, 200, 120, 400, 50);
    fixture.append(row);

    await act(async () => {
      root.render(
        createElement(CompletionFlight, {
          items: [{ id: "t1", kind: "install", status: "running" }],
          enabled: false,
        }),
      );
    });
    await act(async () => {
      root.render(
        createElement(CompletionFlight, {
          items: [{ id: "t1", kind: "install", status: "completed" }],
          enabled: false,
        }),
      );
    });
    expect(container.querySelector(".vx-completion-flight-layer")).toBeNull();

    const css = readFileSync("src/visual/lattice/completion-flight.css", "utf8");
    expect(css).not.toContain('data-motion="static"');
    const layers: string[] = [];
    parse(css, { from: "completion-flight.css" }).walkAtRules("layer", (rule) => {
      layers.push(rule.params.trim());
    });
    expect(layers).not.toContain("visual");
    expect(layers).toEqual(["primitives", "overrides"]);
  });
});
