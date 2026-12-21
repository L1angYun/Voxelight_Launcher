import { readFileSync } from "node:fs";
import { parse, type AtRule, type Rule } from "postcss";
import { describe, expect, it } from "vitest";

const css = readFileSync("src/features/downloads/downloads.css", "utf8");
const taskListSource = readFileSync("src/features/downloads/TaskList.tsx", "utf8");
const pageSource = readFileSync("src/features/downloads/DownloadsPage.tsx", "utf8");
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

function baseRule(selector: string): Rule {
  const found = rulesFor(selector).find(rule => {
    for (let node = rule.parent; node && node.type !== "root"; node = node.parent) {
      if (node.type === "atrule" && node.name === "media") return false;
    }
    return true;
  });
  if (!found) throw new Error(`missing base rule ${selector}`);
  return found;
}

function declarationMap(selector: string): Map<string, string> {
  const found = new Map<string, string>();
  for (const rule of rulesFor(selector)) {
    for (const [property, value] of declarations(rule)) found.set(property, value);
  }
  return found;
}

function mediaRules(maxWidth: number): Rule[] {
  const found: Rule[] = [];
  sheet.walkAtRules("media", (rule: AtRule) => {
    if (!rule.params.includes(`max-width: ${maxWidth}px`)) return;
    rule.walkRules(child => { found.push(child as Rule); });
  });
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

  it("uses the shared panel frost for both Aurora lists and keeps photo contrast protection", () => {
    const panels = declarationMap(':root[data-theme="light"][data-inner-material="layered"] .vx-downloads-stack > :is(.vx-downloads-active, .vx-downloads-history)');
    expect(panels.get("--vx-panel-frost")).toBe("var(--vx-list-frost)");
    expect(panels.get("--glass-sheen")).toBe("var(--vx-list-sheen)");
    // The shared material alone enables blur in full glass and restores opaque fallbacks.
    expect(panels.has("background")).toBe(false);
    expect(css).not.toContain("backdrop-filter");
    const material = readFileSync("src/design/panel-material.css", "utf8");
    expect(material).toContain("--vx-list-frost: var(--vx-photo-panel-frost, 90%)");
    expect(material).toContain("--vx-list-frost: var(--vx-panel-frost)");
  });

  it("keeps the active row on the shared well surface and gives it the 144 px spec height", () => {
    const page = declarationMap(".vx-downloads-page");
    expect(page.get("--downloads-row-height")).toBe("144px");
    expect(page.get("--downloads-progress-row")).toBe("40px");
    expect(page.get("--downloads-progress-height")).toBe("20px");

    const row = baseRule(".vx-task-row");
    const declared = declarations(row);
    expect(declared.get("min-block-size")).toBe("var(--downloads-row-height)");
    expect(declared.get("padding")).toBe("var(--space-4)");
    expect(declared.get("grid-template-rows")).toBe(
      "var(--control-sm) var(--downloads-progress-row) minmax(var(--lh-body), auto)",
    );
    expect(declared.get("gap")).toBe("var(--space-2)");

    // 16 + 32 + 8 + 40 + 8 + 22 + 16 = 142; the minimum rounds the row to 144
    // and stays well inside the 176 px ceiling at 1050.
    const content = token("--space-4") * 2 + token("--control-sm")
      + Number.parseFloat(page.get("--downloads-progress-row")!)
      + token("--lh-body") + token("--space-2") * 2;
    expect(content).toBe(142);
    expect(Number.parseFloat(page.get("--downloads-row-height")!)).toBe(content + 2);
    expect(Number.parseFloat(page.get("--downloads-row-height")!)).toBeLessThanOrEqual(176);

    expect(taskListSource).toMatch(/className="vx-task-row vx-well"/);
    expect(taskListSource).not.toContain("vx-task-row--card");
  });

  it("gives the progress bar room for its drifting dots and keeps the readout box reserved", () => {
    const progress = baseRule(".vx-task-row__progress");
    expect(declarations(progress).get("grid-template-columns")).toBe("minmax(0, 1fr) auto auto");
    expect(declarations(progress).get("min-block-size")).toBe("var(--downloads-progress-row)");
    expect(declarations(baseRule(".vx-task-row__progress .vx-lattice-progress-host")).get("block-size"))
      .toBe("var(--downloads-progress-height)");
    expect(Number.parseFloat(declarationMap(".vx-downloads-page").get("--downloads-progress-height")!)).toBe(20);

    const percent = declarationMap(".vx-task-row__percent");
    expect(percent.get("display")).toBe("inline-flex");
    expect(percent.get("align-items")).toBe("center");
    expect(percent.get("justify-content")).toBe("flex-end");
    // The UI face at title size, never the Doto dot face; the box fits "100%"
    // so rolling digits cannot shift the progress field.
    expect(percent.get("min-inline-size")).toBe("calc(var(--text-title) * 2.6)");
    expect(percent.get("min-block-size")).toBe("var(--lh-title)");
    expect(percent.get("font")).toBe("var(--type-title)");
    expect(percent.get("font-variant-numeric")).toBe("tabular-nums");
  });

  it("folds the oscilloscope under the meta line at 1050 and keeps the row at 168", () => {
    const rules = mediaRules(1179);
    const row = rules.find(rule => rule.selectors.includes(".vx-task-row:not(.vx-task-row--history)"));
    const rowDeclarations = declarations(row!);
    expect(rowDeclarations.get("grid-template-columns")).toBe("minmax(0, 1fr) auto");
    expect(rowDeclarations.get("grid-template-rows")).toBe(
      "var(--control-sm) var(--downloads-progress-row) minmax(var(--lh-body), auto) auto",
    );
    expect(rowDeclarations.get("grid-template-areas")).toContain('"progress percent"');
    expect(rowDeclarations.get("grid-template-areas")).toContain('"meta meta"');
    expect(rowDeclarations.get("grid-template-areas")).toContain('"scope scope"');
    const progress = rules.find(rule => rule.selectors.includes(".vx-task-row__progress"));
    expect(declarations(progress!).get("display")).toBe("contents");
    const scope = rules.find(rule => rule.selectors.includes(".vx-task-row__progress .vx-rate-oscilloscope"));
    expect(declarations(scope!).get("grid-area")).toBe("scope");
    const meta = rules.find(rule => rule.selectors.includes(".vx-task-row__meta"));
    expect(declarations(meta!).get("grid-area")).toBe("meta");
    // 32 header + 40 meter + 22 meta + 18 scope + 3 x 8 gap + 32 padding = 168.
    const content = token("--control-sm") + token("--space-4") * 2
      + Number.parseFloat(declarationMap(".vx-downloads-page").get("--downloads-progress-row")!)
      + token("--lh-body") + 18 + token("--space-2") * 3;
    expect(content).toBe(168);
    expect(content).toBeLessThanOrEqual(176);
  });

  it("reserves the accent for the progress field and the oscilloscope only", () => {
    expect(css).not.toMatch(/var\(--accent/);
    expect(css).not.toContain("--accent-indicator");
    // The two allowed carriers are the shared instruments, never a row colour.
    expect(taskListSource).toContain("<LatticeProgress");
    expect(taskListSource).toContain("<RateOscilloscope");
    expect(taskListSource).not.toMatch(/variant="primary"/);
    expect(declarationMap('.vx-task-row__stage[data-status="running"]').get("color")).toBe("var(--text-secondary)");
    expect(declarationMap('.vx-task-row__stage[data-status="queued"]').get("color")).toBe("var(--text-secondary)");
    expect(declarationMap(".vx-task-row__bytes").get("color")).toBe("var(--text-secondary)");
    expect(declarationMap(".vx-task-row__percent").get("color")).toBe("var(--text-primary)");
  });

  it("keeps the status and stage text visible instead of colour-only", () => {
    const stage = declarationMap(".vx-task-row__stage");
    expect(stage.get("display")).toBe("inline-flex");
    expect(stage.has("background")).toBe(false);
    expect(stage.has("border-radius")).toBe(false);
    expect(declarationMap(".vx-task-row__status").get("display")).toBe("inline-flex");
    expect(taskListSource).toMatch(/\{stageText\}/);
    expect(taskListSource).toMatch(/\{status\}<\/span>/);
  });

  it("paints the history header and rows on one left edge and keeps the table columns", () => {
    const page = declarationMap(".vx-downloads-page");
    expect(page.get("--downloads-kind-column")).toBe("120px");
    expect(page.get("--downloads-size-column")).toBe("96px");
    expect(page.get("--downloads-finished-column")).toBe("140px");
    expect(page.get("--downloads-status-column")).toBe("96px");

    const heading = baseRule(".vx-downloads-history__heading");
    expect(declarations(heading).get("margin-block-end")).toBe("0");
    expect(declarations(heading).get("padding-inline")).toBe("var(--page-panel-inset, var(--inset-panel))");
    expect(declarations(baseRule(".vx-downloads-history__heading .vx-section-heading__row")).get("min-block-size"))
      .toBe("var(--downloads-history-head)");
    expect(page.get("--downloads-history-head")).toBe("56px");
    expect(page.get("--downloads-history-row-compact")).toBe("calc(var(--row-md) + var(--space-1))");
    expect(token("--row-md") + token("--space-1")).toBe(48);

    const row = declarations(baseRule(".vx-task-row--history"));
    expect(row.get("grid-template-columns")).toContain("var(--downloads-name-min)");
    expect(row.get("grid-template-columns")).toContain("var(--downloads-kind-column)");
    expect(row.get("grid-template-columns")).toContain("var(--downloads-size-column)");
    expect(row.get("grid-template-columns")).toContain("var(--downloads-finished-column)");
    expect(row.get("grid-template-columns")).toContain("var(--downloads-status-column)");
    expect(row.get("grid-template-columns")).toContain("var(--downloads-more-column)");
    expect(row.get("min-block-size")).toBe("var(--row-md)");
    expect(row.get("padding-inline")).toBe("var(--page-panel-inset, var(--inset-panel))");
    expect(declarationMap(".vx-downloads-attention").get("padding")).toBe("var(--space-1) 0");
    expect(declarationMap(".vx-downloads-attention .vx-section-heading").get("padding-inline"))
      .toBe("calc(var(--page-panel-inset, var(--inset-panel)) + var(--downloads-panel-edge))");
    expect(declarationMap(".vx-downloads-page").get("--downloads-panel-edge")).toBe("1px");
    expect(page.get("--downloads-more-column")).toBe("var(--control-sm)");
  });

  it("hides the finished date and grows the row to 48 at 1050", () => {
    const rules = mediaRules(1179);
    const row = rules.find(rule => rule.selectors.includes(".vx-task-row--history"));
    const found = declarations(row!);
    expect(found.get("min-block-size")).toBe("var(--downloads-history-row-compact)");
    expect(found.get("grid-template-columns")).not.toContain("--downloads-finished-column");
    const hidden = rules.find(rule => rule.selectors.includes(".vx-task-row--history > .vx-task-row__finished"));
    expect(declarations(hidden!).get("display")).toBe("none");
  });

  it("keeps the attention queue at 72 px with a visible cause", () => {
    expect(declarationMap(".vx-downloads-page").get("--downloads-attention-row")).toBe("72px");
    expect(declarationMap(".vx-downloads-attention__row").get("min-block-size"))
      .toBe("var(--downloads-attention-row)");
    expect(declarationMap(".vx-downloads-attention__cause").get("font")).toBe("var(--type-meta)");
    expect(css).toContain("vx-downloads-attention__cause");
    expect(pageSource).toContain("vx-downloads-attention__cause");
  });

  it("keeps the space between rows inside the parts that fold, so none appears in one frame", () => {
    expect(declarationMap(".vx-task-section--active .vx-task-list").get("gap")).toBe("0");
    expect(declarationMap(".vx-task-list--history").get("gap")).toBe("0");
    expect(declarationMap(".vx-task-row-slot::after").get("block-size")).toBe("var(--space-3)");
    expect(declarationMap(".vx-downloads-attention__rows").has("gap")).toBe(false);
    expect(declarationMap(".vx-downloads-attention__rows > .vx-fold::after").get("block-size")).toBe("var(--space-3)");
    expect(declarationMap(".vx-downloads-attention-fold").get("margin-block-end")).toBe("calc(var(--gap-group) * -1)");
    expect(declarationMap(".vx-downloads-attention-fold::after").get("block-size")).toBe("var(--gap-group)");
  });

  it("uses only role radii and no raw colour or font literals", () => {
    const radii: string[] = [];
    sheet.walkDecls("border-radius", declaration => { radii.push(declaration.value); });
    expect(new Set(radii)).toEqual(new Set(["0", "var(--radius-sm)"]));

    expect(css).not.toMatch(/(?:^|[;{\s])(?:font-size|line-height|font-family):/m);
    expect(css).not.toMatch(/var\(--(?:hairline|surface-solid|bg-base|text-(?:xs|sm|md|lg|xl))\)/);
    expect(css).not.toMatch(/#[0-9a-f]{3,8}\b|rgba?\(|hsla?\(/i);

    const shadows: string[] = [];
    sheet.walkDecls("box-shadow", declaration => { shadows.push(declaration.value); });
    expect(shadows).toEqual(["none"]);
    expect(taskListSource).toContain("vx-task-row--history");
    expect(css).toContain("border-top: var(--rule)");
  });

  it("restores the view() entrance for the first 60 active cards only", () => {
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
    expect(rule.selectors).toEqual([
      ".vx-task-list > .vx-task-row-slot:nth-child(-n + 60) > .vx-task-row",
    ]);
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

  it("disables the active scroll entrance in Lite, reduced motion, reduced transparency and high contrast", () => {
    for (const state of [
      '[data-effects="lite"]',
      '[data-reduced-motion="true"]',
      '[data-reduced-transparency="true"]',
      '[data-high-contrast="true"]',
    ]) {
      const selector = `${state} .vx-task-row`;
      const off = rulesFor(selector)
        .filter(rule => insideLayer(rule, "overrides"))
        .some(rule => (declarations(rule).get("animation") ?? "").split(/\s+/).includes("none"));
      expect(off, `${state} must disable the active card entrance in overrides`).toBe(true);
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
    // The old hand-rolled banner is now the shared ErrorBanner.
    expect([...declarationMap(".vx-downloads-error").keys()]).toEqual(["margin-block-end"]);
    expect(pageSource).toContain("<ErrorBanner");
    expect(pageSource).toContain("<Notice");
    expect(pageSource).not.toContain('role="alert"');
  });
});
