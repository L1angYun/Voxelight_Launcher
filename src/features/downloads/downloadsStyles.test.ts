import { readFileSync } from "node:fs";
import { parse, type Rule } from "postcss";
import { describe, expect, it } from "vitest";
import { MATRIX_READOUT } from "../../visual/lattice/grammar";

const css = readFileSync("src/features/downloads/downloads.css", "utf8");
const tokens = readFileSync("src/design/tokens.css", "utf8");
const sheet = parse(css);

function declarations(rule: Rule): Map<string, string> {
  const found = new Map<string, string>();
  for (const node of rule.nodes ?? []) {
    if (node.type === "decl") found.set(node.prop, node.value);
  }
  return found;
}

function rulesFor(selector: string): Rule[] {
  const found: Rule[] = [];
  sheet.walkRules(rule => {
    if (rule.selectors.includes(selector)) found.push(rule);
  });
  return found;
}

function declarationMap(selector: string): Map<string, string> {
  const found = new Map<string, string>();
  for (const rule of rulesFor(selector)) {
    for (const [property, value] of declarations(rule)) found.set(property, value);
  }
  return found;
}

function token(name: string): number {
  const match = new RegExp(`${name}\\s*:\\s*([^;]+);`).exec(tokens);
  if (!match) throw new Error(`missing token ${name}`);
  const value = Number.parseFloat(match[1]);
  if (!Number.isFinite(value)) throw new Error(`non-numeric token ${name}: ${match[1]}`);
  return value;
}

function insideLayer(rule: Rule, layer: string): boolean {
  for (let node = rule.parent; node && node.type !== "root"; node = node.parent) {
    if (node.type === "atrule" && node.name === "layer" && node.params.split(",").some(name => name.trim() === layer)) {
      return true;
    }
  }
  return false;
}

function insideSupport(rule: Rule, condition: string): boolean {
  for (let node = rule.parent; node && node.type !== "root"; node = node.parent) {
    if (node.type === "atrule" && node.name === "supports" && node.params.includes(condition)) return true;
  }
  return false;
}

describe("downloads stylesheet", () => {
  it("has no private rule colour, temporary mixes or the corner dot decoration", () => {
    expect(css).not.toMatch(/--download-rule|--download-raised/);
    expect(css).not.toMatch(/color-mix\(/);
    expect(css).not.toMatch(/radial-gradient\(/);
    const selectors: string[] = [];
    sheet.walkRules(rule => { selectors.push(...rule.selectors); });
    expect(selectors.some(selector => /\.vx-downloads-empty::after/.test(selector))).toBe(false);
  });

  it("gives a task row one elevation token instead of a three-layer shadow", () => {
    const shadows: string[] = [];
    sheet.walkDecls("box-shadow", declaration => { shadows.push(declaration.value); });
    for (const value of shadows) expect(value).toMatch(/^(?:var\(--[\w-]+\)|none)$/);
    const rowShadows: string[] = [];
    sheet.walkRules(rule => {
      if (rule.selectors.some(selector => /^\[data-theme="light"\] \.vx-task-row$/.test(selector)))
        rule.walkDecls("box-shadow", declaration => { rowShadows.push(declaration.value); });
    });
    expect(rowShadows).toEqual(["var(--shadow-1)"]);
  });

  it("clips an active card slot only while it collapses, so the resting card keeps its shadow", () => {
    const slot = declarationMap(".vx-task-row-slot");
    expect(slot.has("overflow")).toBe(false);
    expect(slot.get("padding-block-end")).toBe("var(--space-2)");
    expect(declarationMap('.vx-task-row-slot[data-exiting="true"]').get("overflow")).toBe("hidden");
    const list = declarationMap(".vx-task-section--active .vx-task-list");
    expect(list.get("gap")).toBe("0");
    expect(list.get("margin-block-end")).toBe("calc(var(--space-2) * -1)");
  });

  it("paints task rows on the opaque card fill so the background grid cannot bleed through", () => {
    const backgrounds: string[] = [];
    sheet.walkRules(rule => {
      if (rule.selectors.length === 1 && rule.selectors[0] === ".vx-task-row")
        rule.walkDecls("background", declaration => { backgrounds.push(declaration.value); });
    });
    expect(backgrounds).toEqual(["var(--surface-card)"]);
  });

  it("gives the in-page error banner a soft fill with a 3px danger side bar", () => {
    const banner = declarationMap(".vx-downloads-error");
    expect(banner.get("border")).toBe("1px solid var(--border-subtle)");
    expect(banner.get("border-inline-start")).toBe("3px solid var(--danger-border)");
    expect(banner.get("background")).toBe("var(--danger-soft)");
  });

  it("sets type only from tokens and keeps Doto for the large percentage", () => {
    expect(css).not.toMatch(/(?:^|[;{\s])(?:font-size|line-height|font-family):/m);
    expect(css).not.toMatch(/var\(--(?:hairline|surface-solid|bg-base|text-(?:xs|sm|md|lg|xl)|text-transfer-volume)\)/);
    expect(declarationMap(".vx-task-row__percent").get("font")).toBe("var(--type-matrix)");
  });

  it("reserves the large dot-readout box so the Lite text keeps the layout", () => {
    const percent = declarationMap(".vx-task-row__percent");
    expect(percent.get("display")).toBe("inline-flex");
    expect(percent.get("align-items")).toBe("flex-end");
    expect(percent.get("justify-content")).toBe("flex-end");
    // Three six-cell glyphs wide, eight rows tall, at the lg 4 px pitch.
    expect(percent.get("min-inline-size")).toBe("calc(var(--matrix-pitch-lg) * 6 * 3)");
    expect(percent.get("min-block-size")).toBe("calc(var(--matrix-pitch-lg) * 8)");
    expect(MATRIX_READOUT.lg.pitch * 6 * 3).toBe(72);
    expect(MATRIX_READOUT.lg.pitch * 8).toBe(32);
  });

  it("keeps the active card within the 188 px budget so three running cards fit the first screen", () => {
    const row = declarationMap(".vx-task-row");
    expect(row.get("padding")).toBe("var(--space-3) var(--space-4)");
    expect(row.get("gap")).toBe("var(--space-2)");
    expect(css).not.toContain(".vx-task-row__footer");
    expect(css).toMatch(/grid-template-areas:\s*"header"\s*"progress";/);

    // DL-01: --type-section and --type-meta carry the integer --lh-subhead and
    // --lh-caption steps instead of a ratio of the font size.
    const sectionLine = token("--lh-subhead");
    const metaLine = token("--lh-caption");
    // Header: the action row (32 px) or title + stage chip (24 + 4 + 24).
    const header = Math.max(
      token("--control-sm"),
      sectionLine + token("--space-1") + token("--space-5"),
    );
    // L-17: the lg matrix readout is 8 rows at the 4 px pitch (32 px) and is
    // taller than the 24 px bytes line, so it sets the readout height.
    const readout = Math.max(sectionLine, MATRIX_READOUT.lg.pitch * 8);
    // Readout + lattice field + meta row, with two 8 px gaps.
    const progress = readout + token("--lattice-progress-height") + metaLine + token("--space-2") * 2;
    const card = token("--space-3") * 2 // vertical padding
      + 2 // top and bottom border
      + token("--space-2") // one grid row gap (message row only exists when shown)
      + header
      + progress;
    expect(card).toBeLessThanOrEqual(188);
  });

  it("reserves the accent for the progress field and oscilloscope and keeps label text neutral", () => {
    expect(declarationMap('.vx-task-row__stage[data-status="running"]').get("color")).toBe("var(--text-secondary)");
    expect(declarationMap(".vx-task-row__rate").get("color")).toBe("var(--text-secondary)");
    expect(declarationMap(".vx-task-row__percent").get("color")).toBe("var(--text-primary)");
    expect(css).not.toMatch(/var\(--accent/);
  });

  it("restores a readout-preserving view() entrance for the first 60 cards", () => {
    const animated: { rule: Rule; declarations: Map<string, string> }[] = [];
    sheet.walkRules(rule => {
      const found = declarations(rule);
      if (found.has("animation-timeline")) animated.push({ rule, declarations: found });
    });
    expect(animated).toHaveLength(1);
    const [{ rule, declarations: entry }] = animated;
    expect(entry.get("animation-timeline")).toBe("view()");
    expect(entry.get("animation-range")).toBe("entry 0% entry 22%");
    expect(entry.get("animation")).toBe("vx-download-row-enter linear both");
    expect(rule.selectors.every(selector => selector.includes(":nth-child(-n + 60)"))).toBe(true);
    expect(insideSupport(rule, "animation-timeline: view()")).toBe(true);
    expect(insideLayer(rule, "features")).toBe(true);

    const frames = new Map<string, Map<string, string>>();
    sheet.walkAtRules("keyframes", atRule => {
      if (atRule.params.trim() !== "vx-download-row-enter") return;
      atRule.walkRules(frame => { frames.set(frame.selector, declarations(frame as Rule)); });
    });
    expect([...frames.get("from")!.keys()].sort()).toEqual(["opacity", "transform"]);
    expect(frames.get("from")!.get("opacity")).toBe("calc(1 - 0.06)");
    expect(frames.get("from")!.get("transform")).toBe("translateY(var(--space-2))");
    expect([...frames.get("to")!.keys()].sort()).toEqual(["opacity", "transform"]);
    expect(frames.get("to")!.get("opacity")).toBe("1");
    expect(frames.get("to")!.get("transform")).toBe("none");
  });

  it("disables the entrance in Lite, reduced motion, reduced transparency and high contrast", () => {
    for (const state of [
      '[data-effects="lite"]',
      '[data-reduced-motion="true"]',
      '[data-reduced-transparency="true"]',
      '[data-high-contrast="true"]',
    ]) {
      const off = rulesFor(`${state} .vx-task-row`)
        .filter(rule => insideLayer(rule, "overrides"))
        .some(rule => (declarations(rule).get("animation") ?? "").split(/\s+/).includes("none"));
      expect(off, `${state} must disable the card entrance in overrides`).toBe(true);
    }
    let mediaOff = false;
    sheet.walkAtRules("media", atRule => {
      if (!atRule.params.includes("prefers-reduced-motion: reduce")) return;
      atRule.walkRules(rule => {
        if (
          insideLayer(rule, "overrides")
          && rule.selectors.includes(".vx-task-row")
          && (declarations(rule as Rule).get("animation") ?? "").split(/\s+/).includes("none")
        ) mediaOff = true;
      });
    });
    expect(mediaOff).toBe(true);
  });

  it("stays inside the five declared cascade layers and has no dead motion selector", () => {
    expect(css).not.toMatch(/@layer\s+(?:visual|components)\b/);
    expect(css).not.toContain('[data-motion="static"]');
  });
});
