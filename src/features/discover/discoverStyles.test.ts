import { readFileSync } from "node:fs";
import { parse, type Rule } from "postcss";
import { describe, expect, it } from "vitest";

// Geometry contracts of discover.css that jsdom cannot lay out: they are checked
// against the declared values, resolved through the design tokens.
const discover = parse(readFileSync("src/features/discover/discover.css", "utf8"));
const tokens = readFileSync("src/design/tokens.css", "utf8");

function token(name: string): number {
  const start = tokens.indexOf(`${name}:`);
  const match = start < 0 ? null : tokens.slice(start + name.length + 1).match(/^\s*(-?\d+(?:\.\d+)?)px\s*;/);
  if (!match) throw new Error(`No px value for ${name}`);
  return Number(match[1]);
}

/** Resolves `0`, `4px`, `var(--x)`, `calc(var(--x) + var(--y))` and `calc(var(--x) * -1)` to px. */
function px(value: string): number {
  const number = (text: string) => {
    const match = text.match(/^(-?\d+(?:\.\d+)?)(?:px)?$/);
    if (!match) throw new Error(`Cannot resolve ${value}`);
    return Number(match[1]);
  };
  const resolved = value.trim().replace(/var\((--[\w-]+)\)/g, (_, name: string) => `${token(name)}px`);
  const parts = resolved.replace(/^calc\((.*)\)$/, "$1").split(/\s+([+*-])\s+/);
  let total = number(parts[0]);
  for (let index = 1; index < parts.length; index += 2) {
    const operand = number(parts[index + 1]);
    total = parts[index] === "+" ? total + operand : parts[index] === "-" ? total - operand : total * operand;
  }
  return total;
}

function mediaOf(rule: Rule): string | undefined {
  for (let parent = rule.parent; parent && parent.type !== "root"; parent = parent.parent) {
    if (parent.type === "atrule" && parent.name === "media") return parent.params;
  }
  return undefined;
}

function declarations(selector: string): Record<string, string> {
  const found: Record<string, string>[] = [];
  discover.walkRules(rule => {
    if (!rule.selectors.includes(selector)) return;
    const values: Record<string, string> = {};
    rule.walkDecls(declaration => { values[declaration.prop] = declaration.value; });
    found.push(values);
  });
  expect(found, selector).toHaveLength(1);
  return found[0];
}

function declarationsIn(selector: string, media: string | undefined): Record<string, string> {
  const found: Record<string, string>[] = [];
  discover.walkRules(rule => {
    if (!rule.selectors.includes(selector) || mediaOf(rule) !== media) return;
    const values: Record<string, string> = {};
    rule.walkDecls(declaration => { values[declaration.prop] = declaration.value; });
    found.push(values);
  });
  expect(found, `${selector} ${media ?? ""}`).toHaveLength(1);
  return found[0];
}

describe("discover result rows", () => {
  it("keeps the closed Load more glide measurable while centering its warning", () => {
    expect(declarations(".vx-discover-load-more > .vx-collapse")["align-self"]).toBe("stretch");
    expect(declarations(".vx-discover-load-more .vx-discover-error")).toMatchObject({
      width: "fit-content", "margin-inline": "auto",
    });
  });

  it("set the 112/120 block height once and let the L-22 skeleton mirror it", () => {
    expect(declarationsIn(".vx-discover-page", undefined)["--discover-row-block"]).toBe("112px");
    expect(declarationsIn(".vx-discover-page", "(max-width: 1179px)")["--discover-row-block"]).toBe("120px");
    expect(declarationsIn(".vx-project-card", undefined)["min-block-size"]).toBe("var(--discover-row-block)");
    expect(declarations(".vx-discover-skeleton .vx-lattice-placeholder__item")["min-block-size"]).toBe("var(--discover-row-block)");
    expect(declarationsIn(".vx-discover-skeleton .vx-lattice-placeholder__item", undefined)["grid-template-columns"])
      .toBe("var(--glyph-lg) minmax(0, 1fr)");
  });

  it("keeps the first result row inside the 320 budget with no panel padding", () => {
    // Header to toolbar 24 (the shared §2.6 gap; the shell's top padding is 24 too), toolbar to workspace 12, heading 32 + 16 below it.
    expect(declarations(".vx-discover-page > .vx-page-header")["margin-block-end"]).toBe("var(--space-5)");
    expect(declarations(".vx-discover-toolbar")["margin-block-end"]).toBe("var(--space-3)");
    expect(declarations(".vx-discover-heading")["margin-block-end"]).toBe("var(--space-4)");
    expect(declarations(".vx-discover-results").padding).toBeUndefined();
    expect(declarations(".vx-discover-results")["padding-block"]).toBeUndefined();
  });

  it("sizes the filter rail to the viewport below the initial workspace edge", () => {
    const page = declarationsIn(".vx-discover-page", undefined);
    expect(page["--discover-rail-offset"]).toBe("176px");
    const rail = declarations(".vx-discover-rail");
    expect(rail["max-block-size"]).toBe("calc(100dvh - var(--shell-height) - var(--discover-rail-offset) - var(--space-4))");
    expect(rail.gap).toBe("var(--space-1)");
    expect(declarations(".vx-discover-rail-rule")["margin-block"]).toBe("0");
    // The selected type's count is a flex sibling, not a second grid row.
    const typeText = declarations(".vx-discover-types .vx-selection__text");
    expect(typeText.display).toBe("flex");
    expect(typeText["justify-content"]).toBe("space-between");
  });

  it("lets the narrow sort trigger grow past its 140 px floor", () => {
    const sort = declarationsIn(".vx-discover-sort", "(max-width: 1179px)");
    expect(sort["min-inline-size"]).toBe("var(--discover-sort-w)");
    expect(sort["inline-size"]).toBe("max-content");
    expect(declarationsIn(".vx-discover-page", "(max-width: 1179px)")["--discover-sort-w"]).toBe("140px");
  });

  it("reserves the 3 px lattice outset inside the results gutter", () => {
    expect(declarations(".vx-discover-results")["padding-inline"]).toBe("var(--space-1)");
    expect(declarations(".vx-discover-heading")["padding-inline"]).toBe("var(--space-3)");
    expect(discover.toString()).toMatch(/\.vx-project-card \{[^}]*--lattice-host-border: 0px;[^}]*padding: var\(--space-3\);/s);
  });
});

describe("discover dialogs", () => {
  const dialogs = ".vx-dialog:is(.vx-install-target, .vx-project-details)";

  it("use the 560 install and 720 project width tokens", () => {
    expect(declarations(".vx-dialog.vx-install-target").width).toContain("var(--dialog-width)");
    expect(declarations(".vx-dialog.vx-project-details").width).toContain("var(--dialog-width-lg)");
  });

  it("keep the footer action in view by scrolling only the body", () => {
    // Column flow is on the base class so it survives the display exit transition.
    const base = declarations(dialogs);
    expect(base["flex-direction"]).toBe("column");
    const open = declarations(`${dialogs}[open]`);
    expect(open.display).toBe("flex");
    expect(open["flex-direction"]).toBeUndefined();
    const body = declarations(`${dialogs} > .vx-dialog__body`);
    expect(body["min-height"]).toBe("0");
  });

  it("give the scrolling body room for the lattice frames and focus rings it would clip", () => {
    const body = declarations(`${dialogs} > .vx-dialog__body`);
    const [, inline, bottom] = body.padding.split(/\s+/);
    const ring = declarations(".vx-install-target__row:focus-visible");
    const ringOuterEdge = px(ring["outline-offset"]) + token("--focus-ring-width");
    expect(px(inline)).toBeGreaterThanOrEqual(ringOuterEdge);
    expect(px(bottom)).toBeGreaterThanOrEqual(ringOuterEdge);
    // The room is taken from the dialog padding, so the content does not move.
    expect(px(body["margin-inline"])).toBe(-px(inline));
    expect(px(body["margin-bottom"])).toBe(-px(bottom));
  });

  it("draws the version rows on the 52px list rhythm", () => {
    const row = declarations(".vx-project-details .vx-resource-row");
    expect(px(row["min-block-size"])).toBe(52);
  });
});

describe("install target rows", () => {
  it("gives the selected lattice frame room between rows", () => {
    // The lattice frame grows 4 px outside the row; 12 px keeps it clear of
    // the next row's border and the New instance card.
    expect(declarations(".vx-install-target__rows").gap).toBe("var(--space-3)");
  });

  it("draw the keyboard focus ring outside the dotted selected frame (spec 2.9)", () => {
    // LatticeFrame sits at inset -lattice-outset with a 2px border drawn inwards:
    // the selected frame covers 1-3px outside the row.
    const frameOuterEdge = token("--lattice-outset");
    const ring = declarations(".vx-install-target__row:focus-visible");
    const inner = px(ring["outline-offset"]);
    expect(inner).toBeGreaterThan(frameOuterEdge);
    // The same 4-6px band as a focused LatticeFrame.
    expect(inner).toBe(token("--focus-ring-offset") + token("--focus-ring-width"));
  });
});
