// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MatrixDigits } from "./MatrixDigits";

let root: Root;
let container: HTMLDivElement;

describe("MatrixDigits", () => {
  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    vi.restoreAllMocks();
  });

  it("preserves exact plain textContent when static or animated", () => {
    act(() => {
      root.render(createElement(MatrixDigits, { text: "42%", animated: false }));
    });
    expect(container.textContent).toBe("42%");
    expect(container.querySelectorAll(".vx-matrix-digits__char")).toHaveLength(0);

    act(() => {
      root.render(createElement(MatrixDigits, { text: "42%", animated: true }));
    });
    expect(container.textContent).toBe("42%");
    expect(container.querySelectorAll(".vx-matrix-digits__char")).toHaveLength(3);
  });

  it("marks only changed numeric digits as flipped after throttle window", () => {
    let now = 1000;
    vi.spyOn(Date, "now").mockImplementation(() => now);

    act(() => {
      root.render(createElement(MatrixDigits, { text: "41%", animated: true }));
    });

    now += 200;
    act(() => {
      root.render(createElement(MatrixDigits, { text: "42%", animated: true }));
    });
    const flipped = [...container.querySelectorAll<HTMLElement>('.vx-matrix-digits__char[data-flipped="true"]')];
    expect(flipped.map((node) => node.textContent)).toEqual(["2"]);
    expect(container.textContent).toBe("42%");
  });
});
