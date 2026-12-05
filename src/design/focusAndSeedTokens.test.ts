// SPDX-License-Identifier: GPL-3.0-only
// DL-01 goals 5 and 6: the focus halo and its three modes, and the tokens seeded
// for later packages. jsdom cannot resolve var() or paint :focus-visible, so the
// declared rules are checked here; the e2e probes measure the painted result.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { parse, type AtRule, type ChildNode, type Root, type Rule } from "postcss";
import { describe, expect, it } from "vitest";
import { MATRIX_READOUT } from "../visual/lattice/grammar";

function sourceFiles(directory: string): string[] {
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) return sourceFiles(path);
    return entry.name.endsWith(".css") ? [path] : [];
  });
}

const sheets = new Map<string, Root>();
function sheet(file: string): Root {
  if (!sheets.has(file)) sheets.set(file, parse(readFileSync(file, "utf8").replace(/\r\n/g, "\n"), { from: file }));
  return sheets.get(file)!;
}

/** Conditions around a rule other than its cascade layer, e.g. "@media (forced-colors: active)". */
function conditions(node: ChildNode): string {
  const chain: string[] = [];
  for (let owner = node.parent; owner && owner.type !== "root"; owner = owner.parent as typeof owner) {
    if (owner.type === "atrule" && (owner as AtRule).name !== "layer") chain.unshift(`@${(owner as AtRule).name} ${(owner as AtRule).params}`);
  }
  return chain.join(" ");
}

/** The declarations of every rule whose selector list contains `selector` under exactly `condition`. */
function declarations(file: string, selector: string, condition = ""): Record<string, string> {
  const found: Record<string, string> = {};
  sheet(file).walkRules((rule: Rule) => {
    if (conditions(rule) !== condition) return;
    if (!rule.selectors.map((value) => value.trim().replace(/\s+/g, " ")).includes(selector)) return;
    rule.each((node) => { if (node.type === "decl") found[node.prop] = node.value; });
  });
  return found;
}

function registered(name: string): Record<string, string> | undefined {
  let found: Record<string, string> | undefined;
  sheet("src/design/tokens.css").walkAtRules("property", (rule) => {
    if (rule.params.trim() !== name) return;
    found = {};
    rule.walkDecls((declaration) => { found![declaration.prop] = declaration.value; });
  });
  return found;
}

const TOKENS = "src/design/tokens.css";
const root = declarations(TOKENS, ":root");
const light = declarations(TOKENS, '[data-theme="light"]');

describe("focus halo and the three focus modes (DL-01 goal 5)", () => {
  it("defines the halo per theme as a mat from the box edge to 1px past the ring", () => {
    expect(root["--focus-halo-color"]).toBe("rgb(7 8 11 / .85)");
    expect(light["--focus-halo-color"]).toBe("rgb(255 255 255 / .9)");
    expect(root["--focus-ring-color"]).toBe("var(--accent-indicator)");
    expect(root["--focus-ring"]).toBe("var(--focus-ring-width) solid var(--focus-ring-color)");
    expect(root["--focus-halo"]).toBe("0 0 0 calc(var(--focus-ring-offset) + var(--focus-ring-width) + 1px) var(--focus-halo-color)");
    expect(root["--focus-halo-inset"]).toBe("inset 0 0 0 calc(1px - var(--focus-ring-offset-inset)) var(--focus-halo-color)");
    expect(root["--focus-halo-field"]).toBe("0 0 0 2px var(--focus-halo-color)");
    expect(root["--field-focus"]).toBe("0 0 0 1px var(--focus-ring-color)");
    expect(root["--shadow-none"]).toBe("0 0 #0000");
    // The active halo belongs to the focused element alone, never to its descendants.
    expect(registered("--focus-halo-active")).toEqual({ syntax: '"*"', inherits: "false" });
  });

  it("drops the halo in Lite and high contrast, and takes Highlight for the ring in forced colours", () => {
    const calm = declarations(TOKENS, ':root:is([data-effects="lite"], [data-high-contrast="true"])');
    expect(calm).toEqual({ "--focus-halo-color": "transparent" });
    // Lite and high contrast keep the accent ring (R9 §2.12: the accent marks keyboard focus in every tier).
    const forced = declarations(TOKENS, ":root", "@media (forced-colors: active)");
    expect(forced["--focus-ring-color"]).toBe("Highlight");
    expect(forced["--focus-halo-color"]).toBe("transparent");
  });

  it("puts every focusable element in the control mode from the base layer", () => {
    expect(declarations("src/design/global.css", ":focus-visible")).toEqual({
      "--focus-halo-active": "var(--focus-halo)",
      outline: "var(--focus-ring)",
      "outline-offset": "var(--focus-ring-offset)",
      "box-shadow": "var(--focus-halo-active)",
    });
    const textField = ':is(input:not([type="range"], [type="checkbox"], [type="radio"], [type="color"], [type="button"], [type="submit"], [type="reset"]), select, textarea)';
    expect(declarations("src/design/global.css", `${textField}:focus`)["box-shadow"]).toBe("var(--field-focus), var(--focus-halo-active, var(--shadow-none))");
    expect(declarations("src/design/global.css", `${textField}:focus-visible`)).toEqual({ "--focus-halo-active": "var(--focus-halo-field)" });
  });

  it("offers control, inset and field modes, and the button composes the halo with its own shadow", () => {
    const controls = "src/design/controls.css";
    expect(declarations(controls, '[data-focus-mode="control"]:focus-visible')).toMatchObject({
      "--focus-halo-active": "var(--focus-halo)", "outline-offset": "var(--focus-ring-offset)",
    });
    expect(declarations(controls, '[data-focus-mode="inset"]:focus-visible')).toMatchObject({
      "--focus-halo-active": "var(--focus-halo-inset)", "outline-offset": "var(--focus-ring-offset-inset)",
    });
    expect(declarations(controls, '[data-focus-mode="field"]:focus')).toMatchObject({
      "border-color": "var(--focus-ring-color)", "box-shadow": "var(--field-focus), var(--focus-halo-active, var(--shadow-none))",
    });
    expect(declarations(controls, '[data-focus-mode="field"]:focus-visible')).toEqual({ "--focus-halo-active": "var(--focus-halo-field)" });
    expect(declarations(controls, ".vx-button")["box-shadow"]).toBe("var(--button-shadow), var(--focus-halo-active, var(--shadow-none))");
    // The modes are primitives: no feature selector rides along.
    sheet(controls).walkRules((rule) => {
      if (rule.selector.includes("data-focus-mode")) expect(rule.selector).not.toMatch(/\.vx-(?!button)/);
    });
  });

  it("hands the halo over wherever an element hands its ring to another element", () => {
    // The base rule paints the halo as a box-shadow, so an element that hides its own
    // ring (outline: none in its focus state) must also drop the halo, or it keeps a
    // dark or white band around nothing.
    const withoutGroups = (selector: string) => {
      let out = "";
      for (let at = 0; at < selector.length; at++) {
        const group = /^:(?:has|not)\(/.exec(selector.slice(at));
        if (!group) { out += selector[at]; continue; }
        let depth = 1;
        for (at += group[0].length; at < selector.length && depth; at++) {
          if (selector[at] === "(") depth++;
          else if (selector[at] === ")") depth--;
        }
        at--;
      }
      return out;
    };
    const subject = (selector: string) => withoutGroups(selector).trim().split(/\s*[\s>+~]\s*/).at(-1) ?? "";
    const own = (rule: Rule) => {
      const values: Record<string, string> = {};
      rule.each((node) => { if (node.type === "decl") values[node.prop] = node.value; });
      return values;
    };
    const leaks: string[] = [];
    for (const file of sourceFiles("src")) {
      const rules: Rule[] = [];
      sheet(file).walkRules((rule) => { if (!/forced-colors/.test(conditions(rule))) rules.push(rule); });
      for (const rule of rules) {
        if (own(rule).outline !== "none") continue;
        for (const selector of rule.selectors.map((value) => value.trim())) {
          if (/:not\(:focus-visible\)/.test(selector) || !/:focus(?:-visible)?$/.test(subject(selector))) continue;
          const values = own(rule);
          if (values["--focus-halo-active"] === "var(--shadow-none)" || values["box-shadow"] !== undefined) continue;
          // A :focus rule may hide the ring for pointer focus while a :focus-visible rule
          // restores it, or hands the halo over there.
          const visible = selector.replace(/:focus$/, ":focus-visible");
          const sibling = rules.filter((other) => other !== rule && other.selectors.map((value) => value.trim()).includes(visible)).map(own);
          if (sibling.some((values) => (values.outline !== undefined && values.outline !== "none") || values["--focus-halo-active"] === "var(--shadow-none)")) continue;
          leaks.push(`${file.replace(/\\/g, "/")}: ${selector}`);
        }
      }
    }
    expect(leaks).toEqual([]);
  });
});

describe("tokens seeded for later packages (DL-01 goal 6)", () => {
  it("seeds the lattice grammar with DPR-snapped pitches", () => {
    expect(root).toMatchObject({
      "--lattice-pitch": "22px", "--lattice-pitch-fine": "6px", "--lattice-pitch-card": "var(--space-2)",
      "--lattice-dot-size": "2px", "--matrix-pitch": "3px", "--matrix-dot": "2px", "--dpr": "1",
      "--lattice-pitch-snap": "var(--lattice-pitch)", "--lattice-pitch-fine-snap": "var(--lattice-pitch-fine)",
      "--lattice-frame": "2px dotted var(--text-primary)",
    });
    expect(declarations(TOKENS, ":root", "@supports (width: round(22px, 1px))")).toEqual({
      "--lattice-pitch-snap": "calc(round(var(--lattice-pitch) * var(--dpr), 1px) / var(--dpr))",
      "--lattice-pitch-fine-snap": "calc(round(var(--lattice-pitch-fine) * var(--dpr), 1px) / var(--dpr))",
    });
    // The fallback table for an engine without round(): whole device pixels at 125% and 175%.
    expect(declarations(TOKENS, ":root", "@media (resolution: 1.25dppx)")).toEqual({ "--lattice-pitch-snap": "22.4px", "--lattice-pitch-fine-snap": "6.4px" });
    expect(declarations(TOKENS, ":root", "@media (resolution: 1.75dppx)")).toEqual({ "--lattice-pitch-snap": "22.286px", "--lattice-pitch-fine-snap": "6.286px" });
    for (const [pitch, ratio, snapped] of [[22, 1.25, 22.4], [6, 1.25, 6.4], [22, 1.75, 22.286], [6, 1.75, 6.286]])
      expect(Math.round(pitch * ratio) / ratio).toBeCloseTo(snapped, 3);
    // World dots are named by role; the old name stays one release as an alias.
    expect(root["--lattice-dot-macro"]).toBe("rgb(236 231 218 / 12%)");
    expect(light["--lattice-dot-macro"]).toBe("rgb(36 37 34 / 12%)");
    expect(root["--lattice-dot"]).toBe("var(--lattice-dot-macro)");
    expect(light["--lattice-dot"]).toBeUndefined();
  });

  it("keeps the matrix readout geometry to one source across TS and CSS", () => {
    // tokens.css owns the base pair; the large pair is derived with the
    // component because tokens.css is frozen this round. The base pair must
    // equal the TS values, and the same +1 px in CSS and +1 in MATRIX_READOUT
    // keeps the large pair equal too.
    expect(root["--matrix-pitch"]).toBe(`${MATRIX_READOUT.md.pitch}px`);
    expect(root["--matrix-dot"]).toBe(`${MATRIX_READOUT.md.dot}px`);
    const matrix = "src/components/ui/matrix-digits.css";
    expect(declarations(matrix, ":root")).toEqual({
      "--matrix-pitch-lg": "calc(var(--matrix-pitch) + 1px)",
      "--matrix-dot-lg": "calc(var(--matrix-dot) + 1px)",
    });
    expect(MATRIX_READOUT.lg.pitch - MATRIX_READOUT.md.pitch).toBe(1);
    expect(MATRIX_READOUT.lg.dot - MATRIX_READOUT.md.dot).toBe(1);
    // The block is eight cells tall at both sizes: 24px regular, 32px large.
    expect(MATRIX_READOUT.md.pitch * 8).toBe(24);
    expect(MATRIX_READOUT.lg.pitch * 8).toBe(32);
    expect(declarations(matrix, ".vx-matrix-digits")).toMatchObject({
      "block-size": "calc(var(--matrix-pitch) * 8)",
    });
    expect(declarations(matrix, '.vx-matrix-digits[data-size="lg"]')).toEqual({
      "block-size": "calc(var(--matrix-pitch-lg) * 8)",
    });
  });

  it("gives the glass the same two-tone rim in both themes", () => {
    expect(root).toMatchObject({
      "--glass-rim-outer": "rgb(237 233 224 / .22)", "--glass-rim-inner": "inset 0 1px 0 rgb(255 255 255 / .24)",
      "--glass-boundary": "var(--glass-rim-outer)", "--glass-blur-bar": "14px",
    });
    expect(light).toMatchObject({
      "--glass-rim-outer": "rgb(50 45 36 / .22)",
      "--glass-rim-inner": "inset 0 1px 0 rgb(255 255 255 / .95), inset 0 -1px 0 rgb(50 45 36 / .06)",
    });
    // The boundary follows the theme's rim through var(), so the light theme no longer draws the dark rim.
    expect(light["--glass-boundary"]).toBeUndefined();
  });

  it("seeds the status marks, glyph sizes, menu offset and the cold-ink overlay", () => {
    expect(root).toMatchObject({
      "--mark-sm": "6px", "--mark-md": "8px", "--glyph-sm": "24px", "--glyph-md": "32px", "--glyph-lg": "48px",
      "--surface-overlay": "#22252b",
    });
    const generated = declarations(TOKENS, ":root");
    expect(generated["--overlay-offset-menu"]).toBe("4px");
    expect(generated["--overlay-offset"]).toBe("8px");
  });

  it("registers the ambient colours and the accent scale as colours that transition together", () => {
    for (const index of [0, 1, 2, 3])
      expect(registered(`--ambient-color-${index}`)).toEqual({ syntax: '"<color>"', inherits: "true", "initial-value": "transparent" });
    for (const name of ["--accent", "--accent-hover", "--accent-active", "--accent-ink", "--accent-indicator", "--accent-foreground"])
      expect(registered(name)?.syntax, name).toBe('"<color>"');
    const accent = declarations(TOKENS, ":root").transition.split(",").map((part) => part.trim());
    expect(accent).toEqual([
      "--accent var(--duration-slow) var(--ease-out)",
      "--accent-hover var(--duration-slow) var(--ease-out)",
      "--accent-active var(--duration-slow) var(--ease-out)",
      "--accent-ink var(--duration-slow) var(--ease-out)",
      "--accent-indicator var(--duration-slow) var(--ease-out)",
      // The text on the accent flips at the midpoint instead of passing through grey.
      "--accent-foreground var(--duration-slow) var(--ease-color-switch)",
    ]);
    expect(root["--ease-color-switch"]).toBe("linear(0, 0 50%, 1 50%, 1)");
    const ambient = declarations(TOKENS, ':root:where([data-motion-tier="fade"], [data-motion-tier="none"]) :is(.vx-ambient, .vx-ambient-overlay)');
    expect(ambient.transition.split(",").map((part) => part.trim()))
      .toEqual([0, 1, 2, 3].map((index) => `--ambient-color-${index} var(--duration-ambient) var(--ease-out)`));
    // 450ms in Lite and the fade tier, 0s in the none tier (the generated motion block).
    expect(declarations(TOKENS, ':root[data-motion-tier="none"]')["--duration-ambient"]).toBe("0s");
  });
});
