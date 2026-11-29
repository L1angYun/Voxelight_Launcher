// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AnchoredListbox } from "./AnchoredListbox";

vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({
    effects: "lite",
    reducedMotion: false,
    reducedTransparency: false,
    highContrast: false,
  }),
}));

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("AnchoredListbox trigger truncation title", () => {
  it("omits trigger title when text fits and sets it only when truncated", async () => {
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(120);
    vi.spyOn(HTMLElement.prototype, "scrollWidth", "get").mockImplementation(function (this: HTMLElement) {
      return this.textContent?.includes("Truncated") ? 240 : 80;
    });

    await act(async () => {
      root.render(
        createElement(AnchoredListbox, {
          value: "short",
          onChange: () => {},
          "aria-label": "Picker",
          options: [
            { value: "short", label: "Short", metadata: "1.21.1" },
            { value: "long", label: "Truncated label", metadata: "Truncated metadata" },
          ],
        }),
      );
    });

    expect(container.querySelector(".vx-select__value")?.getAttribute("title")).toBeNull();
    expect(container.querySelector(".vx-select__metadata")?.getAttribute("title")).toBeNull();

    await act(async () => {
      root.render(
        createElement(AnchoredListbox, {
          value: "long",
          onChange: () => {},
          "aria-label": "Picker",
          options: [
            { value: "short", label: "Short", metadata: "1.21.1" },
            { value: "long", label: "Truncated label", metadata: "Truncated metadata" },
          ],
        }),
      );
    });

    expect(container.querySelector(".vx-select__value")?.getAttribute("title")).toBe("Truncated label");
    expect(container.querySelector(".vx-select__metadata")?.getAttribute("title")).toBe("Truncated metadata");
  });
});
