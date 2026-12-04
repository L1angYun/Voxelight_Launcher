// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse } from "postcss";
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

function declarationsFor(file: string, selector: string): Record<string, string> {
  const found: Record<string, string> = {};
  parse(readFileSync(file, "utf8")).walkRules((rule) => {
    if (!rule.selectors.some(candidate => candidate.trim() === selector)) return;
    rule.walkDecls((declaration) => { found[declaration.prop] = declaration.value; });
  });
  return found;
}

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
