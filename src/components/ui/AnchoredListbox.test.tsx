// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse } from "postcss";
import { act, createElement, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AnchoredListbox, AnchoredPopup, useAnchoredPopup } from "./AnchoredListbox";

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
  vi.unstubAllGlobals();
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

function declarationsFor(file: string, selector: string): Record<string, string> {
  const found: Record<string, string> = {};
  parse(readFileSync(file, "utf8")).walkRules((rule) => {
    if (!rule.selectors.some(candidate => candidate.trim() === selector)) return;
    rule.walkDecls((declaration) => { found[declaration.prop] = declaration.value; });
  });
  return found;
}

describe("Anchored popup trigger follow", () => {
  it("keeps its gap while the trigger rises and stops after two still frames", async () => {
    let rect = new DOMRect(100, 200, 240, 48);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return this.getAttribute("data-testid") === "anchor" ? rect : new DOMRect();
    });
    const frames: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", vi.fn((callback: FrameRequestCallback) => {
      frames.push(callback);
      return frames.length;
    }));
    vi.stubGlobal("cancelAnimationFrame", vi.fn());

    function Harness() {
      const triggerRef = useRef<HTMLButtonElement>(null);
      const popup = useAnchoredPopup({ triggerRef, count: 2, row: "md" });
      return createElement("div", null,
        createElement("button", { ref: triggerRef, type: "button", "data-testid": "anchor", onClick: popup.show }, "Open"),
        createElement(AnchoredPopup, { popup }, createElement("div", null, "Menu")));
    }

    await act(async () => root.render(createElement(Harness)));
    const trigger = container.querySelector<HTMLButtonElement>('[data-testid="anchor"]')!;
    await act(async () => trigger.click());
    const popup = () => document.querySelector<HTMLElement>(".vx-anchored-popup")!;
    expect(popup().style.top).toBe("256px");
    expect(frames).toHaveLength(1);

    // The dock rises 10 px: the menu follows in the same frame, keeping its gap.
    rect = new DOMRect(100, 190, 240, 48);
    await act(async () => frames.shift()!(16));
    expect(popup().style.top).toBe("246px");
    expect(frames).toHaveLength(1);

    // Two unchanged frames end the chase; a later movement no longer moves it.
    await act(async () => frames.shift()!(32));
    expect(popup().style.top).toBe("246px");
    expect(frames).toHaveLength(1);
    await act(async () => frames.shift()!(48));
    expect(frames).toHaveLength(0);

    rect = new DOMRect(100, 150, 240, 48);
    expect(frames).toHaveLength(0);
    expect(popup().style.top).toBe("246px");
  });
});

describe("AnchoredListbox option icon sizing", () => {
  it("matches the instance icon to the option icon column", () => {
    const option = declarationsFor("src/components/ui/AnchoredListbox.css", '.vx-select__option[data-has-icon="true"]');
    const icon = declarationsFor("src/components/instance-icon.css", ".vx-instance-icon");
    // DL-01 token hygiene: --icon-lg is always defined, so the column carries no fallback.
    expect(option["grid-template-columns"]).toMatch(/^var\(--icon-lg\) /);
    expect(icon.width).toBe("var(--icon-lg)");
    expect(icon.height).toBe("var(--icon-lg)");
  });
});
