// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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
    ]);
    expect(
      detectNewlyCompleted(prev, [
        { id: "a", status: "completed" },
        { id: "b", status: "completed" },
        { id: "c", status: "completed" },
        { id: "d", status: "completed" },
        { id: "e", status: "completed" },
      ]),
    ).toEqual(["a", "b"]);
  });

  it("spawns up to 3 flights on completion and cleans up on animationend", async () => {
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
      { id: "t1", status: "running" },
      { id: "t2", status: "running" },
      { id: "t3", status: "queued" },
      { id: "t4", status: "running" },
    ];
    await act(async () => {
      root.render(createElement(CompletionFlight, { items: initialItems, enabled: true }));
    });
    expect(container.querySelectorAll(".vx-completion-flight")).toHaveLength(0);

    await act(async () => {
      root.render(
        createElement(CompletionFlight, {
          items: initialItems.map((item) => ({ ...item, status: "completed" })),
          enabled: true,
        }),
      );
    });

    const flights = [...container.querySelectorAll<HTMLElement>(".vx-completion-flight")];
    expect(flights).toHaveLength(3);

    await act(async () => {
      flights[0].dispatchEvent(new Event("animationend", { bubbles: true }));
      flights[0].dispatchEvent(new Event("webkitAnimationEnd", { bubbles: true }));
    });
    expect(container.querySelectorAll(".vx-completion-flight")).toHaveLength(2);
  });

  it("renders and measures nothing while disabled, even as queued or running items change", async () => {
    const target = document.createElement("button");
    target.setAttribute("data-page", "library");
    mockRect(target, 40, 20, 80, 32);
    fixture.append(target);

    const row = document.createElement("article");
    row.setAttribute("data-task-id", "t1");
    mockRect(row, 200, 120, 400, 50);
    fixture.append(row);
    const measure = vi.spyOn(row, "getBoundingClientRect");

    await act(async () => {
      root.render(
        createElement(CompletionFlight, {
          items: [{ id: "t1", status: "queued" }],
          enabled: false,
        }),
      );
    });
    await act(async () => root.render(createElement(CompletionFlight, {
      items: [{ id: "t1", status: "running" }], enabled: false,
    })));
    await act(async () => {
      root.render(
        createElement(CompletionFlight, {
          items: [{ id: "t1", status: "completed" }],
          enabled: false,
        }),
      );
    });
    expect(measure).not.toHaveBeenCalled();
    expect(container.querySelector(".vx-completion-flight-layer")).toBeNull();
  });
});
