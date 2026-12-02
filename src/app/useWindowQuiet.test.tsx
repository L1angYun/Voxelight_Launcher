// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { useWindowQuiet, type QuietMode } from "./useWindowQuiet";

let root: Root;
let container: HTMLDivElement;
let currentMode: QuietMode;

function Harness({ gameRunning }: { gameRunning: boolean }) {
  currentMode = useWindowQuiet(gameRunning);
  return null;
}

function setDocumentHidden(hidden: boolean) {
  Object.defineProperty(document, "hidden", {
    configurable: true,
    value: hidden,
  });
}

describe("useWindowQuiet", () => {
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
    setDocumentHidden(false);
  });

  it("defaults to none and switches to unfocused on window blur and focus", () => {
    act(() => {
      root.render(createElement(Harness, { gameRunning: false }));
    });
    expect(currentMode).toBe("none");

    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    expect(currentMode).toBe("unfocused");

    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(currentMode).toBe("none");
  });

  it("switches to unfocused when document becomes hidden and restores when visible", () => {
    act(() => {
      root.render(createElement(Harness, { gameRunning: false }));
    });
    expect(currentMode).toBe("none");

    act(() => {
      setDocumentHidden(true);
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(currentMode).toBe("unfocused");

    act(() => {
      setDocumentHidden(false);
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(currentMode).toBe("none");
  });

  it("prioritizes running over focus and visibility state", () => {
    act(() => {
      root.render(createElement(Harness, { gameRunning: true }));
    });
    expect(currentMode).toBe("running");

    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    expect(currentMode).toBe("running");

    act(() => {
      root.render(createElement(Harness, { gameRunning: false }));
    });
    expect(currentMode).toBe("unfocused");
  });
});
