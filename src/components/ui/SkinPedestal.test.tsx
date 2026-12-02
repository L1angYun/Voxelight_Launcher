// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { SkinPedestal } from "./SkinPedestal";

let container: HTMLDivElement;
let root: Root;

describe("SkinPedestal", () => {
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

  it("renders a 25-dot isometric plinth with the requested lighting preset", async () => {
    await act(async () => {
      root.render(createElement(SkinPedestal, { lighting: "hearth" }));
    });
    const el = container.querySelector<HTMLElement>(".vx-skin-pedestal")!;
    expect(el).not.toBeNull();
    expect(el.getAttribute("aria-hidden")).toBe("true");
    expect(el.dataset.lighting).toBe("hearth");
    expect(el.querySelectorAll("polygon.vx-skin-pedestal__plane")).toHaveLength(3);
    expect(el.querySelectorAll(".vx-skin-pedestal__dots rect")).toHaveLength(25);
  });
});
