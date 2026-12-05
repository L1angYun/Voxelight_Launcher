import { readFileSync } from "node:fs";
import { parse, type Rule } from "postcss";
import { describe, expect, it } from "vitest";

// Geometry and layer contracts jsdom cannot compute: the placeholder's 4 px
// field and its row-coordinate sweep are checked against the declared CSS.
const sheet = parse(readFileSync("src/visual/lattice/lattice-placeholder.css", "utf8"), {
  from: "src/visual/lattice/lattice-placeholder.css",
});

function customProperty(name: string): string {
  let value = "";
  sheet.walkDecls(name, (declaration) => { value = declaration.value.trim(); });
  return value;
}

function onlyLayerConditions(rule: Rule): boolean {
  let parent = rule.parent;
  while (parent) {
    if (parent.type === "root") return true;
    if (parent.type === "atrule" && parent.name !== "layer") return false;
    parent = parent.parent;
  }
  return true;
}

/** Declarations of a primitive selector, merged across its base rules and leaving out responsive/override copies. */
function declarations(selector: string): Record<string, string> {
  const values: Record<string, string> = {};
  let rules = 0;
  sheet.walkRules((rule) => {
    if (!rule.selectors.includes(selector)) return;
    if (!onlyLayerConditions(rule)) return;
    rules += 1;
    rule.walkDecls((declaration) => { values[declaration.prop] = declaration.value; });
  });
  expect(rules, selector).toBeGreaterThan(0);
  return values;
}

describe("LatticePlaceholder field", () => {
  it("derives a device-snapped 4 px pitch from the fine token and builds its own 4 x 4 tile", () => {
    expect(customProperty("--lattice-placeholder-pitch"))
      .toBe("calc(var(--lattice-pitch-fine) - var(--space-half))");

    const snaps: string[] = [];
    sheet.walkDecls("--lattice-placeholder-pitch-snap", (declaration) => { snaps.push(declaration.value.trim()); });
    expect(snaps).toContain("var(--lattice-placeholder-pitch)");
    expect(snaps).toContain("calc(round(var(--lattice-placeholder-pitch) * var(--dpr), 1px) / var(--dpr))");

    const tile = customProperty("--lattice-placeholder-tile");
    expect(tile).toContain("viewBox='0 0 4 4'");
    expect(tile).toContain("width='2' height='2'");
    expect(tile).toContain("shape-rendering='crispEdges'");
  });

  it("is a row-wide band in row coordinates, not a per-block percentage", () => {
    expect(declarations(".vx-lattice-placeholder__item")["container-type"]).toBe("inline-size");

    const sweep = declarations(".vx-lattice-placeholder .vx-lattice-placeholder__sweep");
    expect(sweep["--lattice-placeholder-band-width"]).toBe("25cqw");
    expect(sweep["background-size"]).toBe("var(--lattice-placeholder-band-width) 100%");
    expect(sweep["background-image"]).toContain("var(--lattice-placeholder-band-peak)");
    expect(sweep.opacity).toBe("calc(var(--opacity-decor-strong) + .2)");
    expect(customProperty("--lattice-placeholder-band-peak"))
      .toBe("color-mix(in oklab, var(--accent-indicator) 75%, var(--optical-warm))");

    const positions: string[] = [];
    sheet.walkAtRules("keyframes", (atRule) => {
      if (atRule.params !== "vx-lattice-placeholder-sweep") return;
      atRule.walkDecls("background-position-x", (declaration) => { positions.push(declaration.value.trim()); });
    });
    expect(positions).toHaveLength(2);
    expect(positions[0]).toBe("calc(100cqw - var(--lattice-placeholder-block-x))");
    expect(positions[1]).toBe("calc(-1 * var(--lattice-placeholder-band-width) - var(--lattice-placeholder-block-x))");
  });

  it("offsets the icon, bars and chips by their own row x so one band lights them all together", () => {
    expect(declarations(".vx-lattice-placeholder__block")["--lattice-placeholder-block-x"]).toBe("0px");
    for (const selector of [".vx-lattice-placeholder__title", ".vx-lattice-placeholder__line", ".vx-lattice-placeholder__chip"])
      expect(declarations(selector)["--lattice-placeholder-block-x"]).toBe("var(--lattice-placeholder-body-x)");
    expect(declarations(".vx-lattice-placeholder__chips")["--lattice-placeholder-chip-step"])
      .toBe("calc(var(--space-8) + var(--space-2))");
    expect(declarations(".vx-lattice-placeholder__chip:nth-child(2)")["--lattice-placeholder-block-x"])
      .toBe("calc(var(--lattice-placeholder-body-x) + var(--lattice-placeholder-chip-step))");
    expect(declarations(".vx-lattice-placeholder__chip:nth-child(3)")["--lattice-placeholder-block-x"])
      .toBe("calc(var(--lattice-placeholder-body-x) + var(--lattice-placeholder-chip-step) + var(--lattice-placeholder-chip-step))");
  });

  it("drops the second description bar above the one-line row width", () => {
    const queries: string[] = [];
    const hidden: string[] = [];
    sheet.walkAtRules("container", (atRule) => {
      queries.push(atRule.params);
      atRule.walkRules((rule) => { hidden.push(rule.selector); });
    });
    expect(queries).toEqual(["vx-lattice-placeholder-row (min-width: 760px)"]);
    expect(hidden).toEqual([
      '.vx-lattice-placeholder[data-variant="media"] .vx-lattice-placeholder__description-line:nth-child(2)',
    ]);
  });
});
