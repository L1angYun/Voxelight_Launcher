// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ScenicOverlay } from "./ScenicOverlay";

let container: HTMLDivElement;
let root: Root;

describe("ScenicOverlay", () => {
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

  it("renders nothing when inactive and detaches key handler", async () => {
    const onExit = vi.fn();
    await act(async () => {
      root.render(createElement(ScenicOverlay, { active: false, exitLabel: "Return", onExit }));
    });
    expect(container.querySelector(".vx-scenic-overlay")).toBeNull();
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(onExit).not.toHaveBeenCalled();
  });

  it("exits on Escape, backdrop click, and exit button click when active", async () => {
    const onExit = vi.fn();
    await act(async () => {
      root.render(createElement(ScenicOverlay, { active: true, exitLabel: "Return", onExit }));
    });

    const overlay = container.querySelector<HTMLElement>(".vx-scenic-overlay")!;
    const button = container.querySelector<HTMLButtonElement>(".vx-scenic-overlay__exit")!;
    expect(overlay).not.toBeNull();
    expect(button.textContent).toBe("Return");

    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(onExit).toHaveBeenCalledTimes(1);

    await act(async () => {
      overlay.click();
    });
    expect(onExit).toHaveBeenCalledTimes(2);

    await act(async () => {
      button.click();
    });
    expect(onExit).toHaveBeenCalledTimes(3);
  });
});
