// SPDX-License-Identifier: GPL-3.0-only
import { readFileSync } from "node:fs";
import { parse, type AtRule, type Node } from "postcss";
import { describe, expect, it } from "vitest";

// R9 ui-language-spec §3.2 single field ring: an indicator border, a 1px
// --field-focus spread on the field-mode contrast halo (DL-01), and a transparent
// 2px outline inset by 2px. Box shadows disappear in forced colors; the
// transparent outline is what stays visible.
// jsdom cannot paint :focus-visible, so the declared rules are checked here.
function focusRule(file: string, selector: string) {
  const found: Record<string, string>[] = [];
  parse(readFileSync(file, "utf8")).walkRules(rule => {
    if (!rule.selectors.map(value => value.trim()).includes(selector)) return;
    for (let node = rule.parent as Node | undefined; node; node = node.parent as Node | undefined)
      if (node.type === "atrule" && /forced-colors/.test((node as AtRule).params)) return;
    const values: Record<string, string> = {};
    rule.walkDecls(declaration => { values[declaration.prop] = declaration.value; });
    found.push(values);
  });
  expect(found, `${selector} in ${file}`).toHaveLength(1);
  return found[0];
}

describe("single field focus ring", () => {
  it.each([
    ["src/features/library/create-instance.css", ".vx-create-version-well:has(.vx-create-version-list:focus-visible)"],
    ["src/components/ui/AnchoredListbox.css", ".vx-select--flat:has(.vx-select__button:focus-visible) .vx-select__surface"],
  ])("%s keeps the forced-colors fallback outline on the painted ring", (file, selector) => {
    const ring = focusRule(file, selector);
    expect(ring["border-color"]).toBe("var(--accent-indicator)");
    expect(ring["box-shadow"]).toBe("var(--field-focus), var(--focus-halo-field)");
    expect(ring.outline).toBe("2px solid transparent");
    expect(ring["outline-offset"]).toMatch(/^var\(--focus-ring-offset-inset(?:, -2px)?\)$/);
  });
});

describe("create dialog close layout", () => {
  it("keeps column flow on the base class while only the open state enables flex", () => {
    const file = "src/features/library/create-instance.css";
    const base = focusRule(file, ".vx-create-dialog");
    expect(base["flex-direction"]).toBe("column");
    const open = focusRule(file, ".vx-create-dialog[open]");
    expect(open.display).toBe("flex");
    expect(open["flex-direction"]).toBeUndefined();
  });

  it("keeps the beta.5 800 x 640 shell with the footer outside the scrolling body", () => {
    const file = "src/features/library/create-instance.css";
    const base = focusRule(file, ".vx-create-dialog");
    expect(base["--create-height"]).toBe("min(640px, calc(100dvh - var(--space-7) - var(--space-6)))");
    expect(base["inline-size"]).toBe("min(var(--dialog-width-xl), calc(100vw - var(--space-6)))");
    expect(base["block-size"]).toBe("var(--create-height)");
    expect(base.padding).toBe("0");
    const body = focusRule(file, ".vx-create-dialog .vx-dialog__body");
    expect(body["flex"]).toBe("1 1 auto");
    expect(body["overflow-y"]).toBe("auto");
    // The thin bar comes from the WebKit pseudo-elements; the standard property would bring back arrow buttons.
    expect(body["scrollbar-width"]).toBeUndefined();
    const footer = focusRule(file, ".vx-create-dialog .vx-dialog__footer");
    expect(footer["flex"]).toBe("none");
    const strip = focusRule(file, ".vx-create-footer");
    expect(strip["min-block-size"]).toBe("calc(var(--space-7) + var(--space-5))");
    expect(strip["border-top"]).toBe("var(--rule)");
  });

  it("keeps the version list as the version mode's one scroll region", () => {
    const file = "src/features/library/create-instance.css";
    const base = focusRule(file, ".vx-create-dialog");
    expect(base["--create-list"]).toBe("calc(var(--row-md) * 4 + var(--space-4))");
    expect(base["--create-folder-list"]).toBeUndefined();
    const main = focusRule(file, ".vx-create-column--main");
    expect(main["overflow-y"]).toBe("auto");
    expect(main.padding).toBe("var(--space-1)");
    const side = focusRule(file, ".vx-create-column--side");
    expect(side["overflow-y"]).toBe("auto");
    expect(side.padding).toBe("var(--space-1)");
    const versionMain = focusRule(file, '.vx-create-columns[data-mode="version"] .vx-create-column--main');
    expect(versionMain.overflow).toBe("hidden");
    expect(focusRule(file, '.vx-create-columns[data-mode="version"] .vx-create-version-field').flex).toBe("1 1 auto");
    expect(focusRule(file, ".vx-create-loader-choices[data-orientation=\"grid\"]")["grid-template-columns"]).toBe("repeat(3, minmax(0, 1fr))");
    const channels = focusRule(file, ".vx-create-categories");
    expect(channels["flex-wrap"]).toBe("nowrap");
    expect(channels["white-space"]).toBe("nowrap");
    expect(focusRule(file, ".vx-create-categories > button")["padding-inline"]).toBe("var(--space-1)");
  });

  it("uses one left edge per column and the 432 / 24 / 296 body grid, main column first", () => {
    const file = "src/features/library/create-instance.css";
    const base = focusRule(file, ".vx-create-dialog");
    expect(base["--create-side"]).toBe("calc(var(--space-8) * 4 + var(--space-6) + var(--space-2))");
    expect(base["--create-main"]).toBe("calc(var(--space-8) * 6 + var(--space-7))");
    const columns = focusRule(file, ".vx-create-columns");
    expect(columns["grid-template-columns"]).toBe("var(--create-main) var(--create-side)");
    expect(columns.gap).toBe("var(--space-5)");
    expect(columns["align-items"]).toBe("stretch");
    const column = focusRule(file, ".vx-create-column");
    expect(column["align-content"]).toBe("start");
    // Groups sit 16 px apart; a group's label and control sit 8 px apart.
    expect(column.gap).toBe("var(--space-4)");
  });

  it("opens the loader version field in one step when the motion tier is calm", () => {
    const file = "src/features/library/create-instance.css";
    // The dialog marks the slot data-static from useMotionTier; the calm tiers
    // cannot animate a layout row that carries the focused field.
    expect(focusRule(file, ".vx-create-loader-slot[data-static]").transition).toBe("none");
  });
});
