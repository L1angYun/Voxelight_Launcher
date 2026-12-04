// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse, type AtRule, type Node } from "postcss";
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

type Sized = { layer: string; declarations: Record<string, string> };
const LAYERS = ["tokens", "base", "primitives", "features", "overrides"];
function sizedRule(file: string, selector: string): Sized {
  const found: Sized = { layer: "", declarations: {} };
  parse(readFileSync(file, "utf8")).walkRules((rule) => {
    if (!rule.selectors.some(candidate => candidate.trim() === selector)) return;
    for (let parent: Node["parent"] = rule.parent; parent; parent = parent.parent) {
      if (parent.type === "atrule" && (parent as AtRule).name === "layer") { found.layer = (parent as AtRule).params.trim(); break; }
    }
    rule.walkDecls((declaration) => { found.declarations[declaration.prop] = declaration.value; });
  });
  return found;
}

describe("AnchoredListbox option glyph sizing", () => {
  it("keeps an instance glyph inside the option icon column", () => {
    const option = sizedRule("src/components/ui/AnchoredListbox.css", ".vx-select__option .vx-instance-glyph");
    const base = sizedRule("src/features/library/library-grid.css", ".vx-instance-glyph");
    expect(option.declarations.width).toBe("var(--icon-lg)");
    expect(option.declarations.height).toBe("var(--icon-lg)");
    // The cube sets its own 48px size in a cascade layer; a constraint in an
    // earlier layer loses to it whatever its specificity.
    expect(base.declarations.width).toBeDefined();
    expect(LAYERS.indexOf(option.layer)).toBeGreaterThanOrEqual(LAYERS.indexOf(base.layer));
  });
});
