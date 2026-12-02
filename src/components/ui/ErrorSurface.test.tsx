// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { ErrorSurface } from "./ErrorSurface";

let container: HTMLDivElement;
let root: Root;

describe("ErrorSurface", () => {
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

  it("preserves role, decorative prism layer, offline frost voxels, and retrying state", async () => {
    await act(async () => {
      root.render(
        createElement(
          ErrorSurface,
          { as: "section", variant: "offline", retrying: true, role: "alert" },
          createElement("p", null, "Bootstrap failed"),
        ),
      );
    });

    const el = container.querySelector<HTMLElement>("section.vx-error-surface")!;
    expect(el).not.toBeNull();
    expect(el.getAttribute("role")).toBe("alert");
    expect(el.dataset.errorVariant).toBe("offline");
    expect(el.dataset.retrying).toBe("true");
    expect(el.querySelector(".vx-error-surface__prism")?.getAttribute("aria-hidden")).toBe("true");
    expect(el.querySelector(".vx-error-surface__frost")?.getAttribute("aria-hidden")).toBe("true");
    expect(el.querySelector(".vx-error-surface__content")?.textContent).toBe("Bootstrap failed");
  });
});
