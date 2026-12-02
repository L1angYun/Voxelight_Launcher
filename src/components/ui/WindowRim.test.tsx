// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { WindowRim } from "./WindowRim";

let container: HTMLDivElement;
let root: Root;

describe("WindowRim", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("exposes quietMode state cleanly while staying aria-hidden", async () => {
    await act(async () => {
      root.render(createElement(WindowRim, { quietMode: "unfocused", pulseKey: 0 }));
    });
    const rim = container.querySelector<HTMLElement>(".vx-window-rim")!;
    expect(rim).not.toBeNull();
    expect(rim.getAttribute("aria-hidden")).toBe("true");
    expect(rim.dataset.quiet).toBe("unfocused");
    expect(rim.querySelector(".vx-window-rim__pulse")).toBeNull();
  });

  it("mounts the bottom completion sweep when pulseKey is positive", async () => {
    await act(async () => {
      root.render(createElement(WindowRim, { quietMode: "none", pulseKey: 2 }));
    });
    const pulse = container.querySelector<HTMLElement>(".vx-window-rim__pulse")!;
    expect(pulse).not.toBeNull();
    expect(pulse.dataset.pulsing).toBe("true");
  });
});
