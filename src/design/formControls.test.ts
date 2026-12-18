// @vitest-environment node
import { readdirSync, readFileSync } from "node:fs";
import { parse, type AtRule, type Node, type Rule } from "postcss";
import { describe, expect, it } from "vitest";

// A checkbox stretched to the full form width pushes its label out of the
// dialog (the modpack dialog showed an empty framed bar and a scrollbar).
describe("form layout rules", () => {
  it("never stretches checkboxes or radios when fields fill a form", () => {
    const offenders: string[] = [];
    for (const file of ["src/design/surfaces.css", "src/design/global.css", "src/design/controls.css"]) {
      parse(readFileSync(file, "utf8")).walkRules((rule) => {
        const stretches = rule.nodes.some((node) => node.type === "decl" && node.prop === "width" && node.value === "100%");
        if (!stretches) return;
        for (const selector of rule.selectors) {
          if (!/(?:^|[\s>])input(?![\w-])/.test(selector)) continue;
          if (!/:not\(\[type="checkbox"\], \[type="radio"\]\)/.test(selector)) offenders.push(`${file}: ${selector}`);
        }
      });
    }
    expect(offenders).toEqual([]);
  });
});

type Context = { media: string; declarations: Record<string, string> };
// Declarations of every rule whose selector list contains `selector` exactly,
// keyed by the media query around it ("" outside any media query).
function rulesFor(file: string, selector: string): Context[] {
  const found: Context[] = [];
  parse(readFileSync(file, "utf8")).walkRules((rule) => {
    if (!rule.selectors.some((candidate) => candidate.trim() === selector)) return;
    let media = "";
    for (let parent: Node["parent"] = rule.parent; parent; parent = parent.parent) {
      if (parent.type === "atrule" && (parent as AtRule).name === "media") { media = (parent as AtRule).params; break; }
    }
    const declarations: Record<string, string> = {};
    rule.walkDecls((declaration) => { declarations[declaration.prop] = declaration.value; });
    found.push({ media, declarations });
  });
  return found;
}
const outsideMedia = (file: string, selector: string) => Object.assign({}, ...rulesFor(file, selector)
  .filter((rule) => !rule.media).map((rule) => rule.declarations)) as Record<string, string>;
// Declarations of the rules whose selector list has a match; by default only
// rules outside any media query, otherwise only inside `media`.
function declarationsMatching(file: string, matches: (selector: string) => boolean, media = ""): Record<string, string> {
  const declarations: Record<string, string> = {};
  parse(readFileSync(file, "utf8")).walkRules((rule) => {
    let ruleMedia = "";
    for (let parent: Node["parent"] = rule.parent; parent; parent = parent.parent) {
      if (parent.type === "atrule" && (parent as AtRule).name === "media") { ruleMedia = (parent as AtRule).params; break; }
    }
    if (media ? !ruleMedia.includes(media) : ruleMedia) return;
    if (!rule.selectors.some((selector) => matches(selector.trim()))) return;
    rule.walkDecls((declaration) => { declarations[declaration.prop] = declaration.value; });
  });
  return declarations;
}
// Element resets live in global.css; the .vx- primitives live in controls.css,
// states.css, roles.css and overlays.css (DL-01, cascade-layer fix).
const controls = (selector: string) => outsideMedia("src/design/controls.css", selector);
const states = (selector: string) => outsideMedia("src/design/states.css", selector);
const roles = (selector: string) => outsideMedia("src/design/roles.css", selector);
const overlays = (selector: string) => outsideMedia("src/design/overlays.css", selector);

type Rgba = { r: number; g: number; b: number; a: number };
function parseColour(value: string): Rgba {
  const hex = /^#([0-9a-f]{6})$/i.exec(value.trim());
  if (hex) {
    const number = Number.parseInt(hex[1], 16);
    return { r: (number >> 16) & 255, g: (number >> 8) & 255, b: number & 255, a: 1 };
  }
  const rgb = /^rgb\(\s*(\d+)\s+(\d+)\s+(\d+)\s*\/\s*([\d.]+)\s*\)$/i.exec(value.trim());
  if (!rgb) throw new Error(`Unsupported colour: ${value}`);
  return { r: Number(rgb[1]), g: Number(rgb[2]), b: Number(rgb[3]), a: Number(rgb[4]) };
}
function composite(foreground: Rgba, background: Rgba): Rgba {
  return {
    r: foreground.r * foreground.a + background.r * (1 - foreground.a),
    g: foreground.g * foreground.a + background.g * (1 - foreground.a),
    b: foreground.b * foreground.a + background.b * (1 - foreground.a),
    a: 1,
  };
}
function luminance({ r, g, b }: Rgba): number {
  const channel = (value: number) => {
    const c = value / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
}
function contrast(first: Rgba, second: Rgba): number {
  const [light, dark] = [luminance(first), luminance(second)].sort((a, b) => b - a);
  return (light + 0.05) / (dark + 0.05);
}

describe("shared field states", () => {
  it("uses the tertiary hint colour for placeholders in both themes", () => {
    expect(controls("input::placeholder")).toEqual({ color: "var(--text-tertiary)", opacity: "1" });
    expect(controls("textarea::placeholder")).toEqual({ color: "var(--text-tertiary)", opacity: "1" });
  });

  it("keeps the placeholder above 4.5:1 on the composited field surface and lighter than entered text", () => {
    const tokens = (selector: string) => outsideMedia("src/design/tokens.css", selector);
    for (const selector of [":root", '[data-theme="light"]']) {
      const theme = tokens(selector);
      const control = parseColour(theme["--surface-control"]);
      for (const surface of [parseColour(theme["--surface-overlay"]), parseColour(theme["--surface-panel"])]) {
        const field = composite(control, surface);
        const placeholder = contrast(parseColour(theme["--text-tertiary"]), field);
        const entered = contrast(parseColour(theme["--text-primary"]), field);
        expect(placeholder, selector).toBeGreaterThanOrEqual(4.5);
        expect(placeholder, selector).toBeLessThan(entered);
      }
    }
  });

  it("dims disabled fields with the disabled text token at full opacity, not element opacity", () => {
    expect(states(":where(input, select, textarea):disabled")).toMatchObject({ opacity: "1", cursor: "not-allowed" });
    const fields = declarationsMatching("src/design/states.css", (selector) => selector.startsWith(":where(input:not("));
    // L-23: the dedicated disabled rung keeps >= 3:1 on panel and sunken.
    expect(fields).toMatchObject({ color: "var(--text-disabled)", "border-color": "var(--border-subtle)" });
    expect(fields["background-color"]).toBe("color-mix(in oklab, var(--surface-control) 55%, transparent)");
    // The field ladder dims with colour, never with the element-wide opacity.
    expect(fields).not.toHaveProperty("opacity");
    const forced = rulesFor("src/design/states.css", ":where(input, select, textarea):disabled")
      .find((rule) => rule.media.includes("forced-colors"));
    expect(forced?.declarations).toMatchObject({ color: "GrayText", "border-color": "GrayText" });
  });

  it("keeps the disabled text rung at 3:1 on panel and sunken in both themes", () => {
    for (const selector of [":root", '[data-theme="light"]']) {
      const theme = outsideMedia("src/design/tokens.css", selector);
      const text = parseColour(theme["--text-disabled"]);
      // --surface-sunken resolves to --world-ink in both themes.
      const surfaces = { panel: parseColour(theme["--surface-panel"]), sunken: parseColour(theme["--world-ink"]) };
      for (const [name, surface] of Object.entries(surfaces)) {
        expect.soft(contrast(text, surface), `${selector} ${name}`).toBeGreaterThanOrEqual(3);
      }
    }
  });

  it("keeps a pressed toggle on the neutral pressed fill, including on hover", () => {
    const pressed = controls('.vx-button:where([aria-pressed="true"]):not(.vx-button--primary)');
    expect(pressed).toEqual({
      background: "var(--fill-pressed)",
      color: "var(--text-primary)",
      "border-color": "var(--border-strong)",
      "--button-shadow": "var(--shadow-none)",
    });
    const hovered = declarationsMatching("src/design/controls.css",
      (selector) => selector.includes('[aria-pressed="true"]') && selector.includes(":hover"), "hover: hover");
    expect(hovered).toMatchObject({ background: "var(--fill-pressed)", "border-color": "var(--border-strong)" });
    // DL-05 / R16: a pressed toggle never borrows the accent colour.
    expect(JSON.stringify([pressed, hovered])).not.toMatch(/--accent/);
    const forced = rulesFor("src/design/controls.css", '.vx-button[aria-pressed="true"]')
      .find((rule) => rule.media.includes("forced-colors"));
    expect(forced?.declarations.outline).toBe("2px solid Highlight");
  });

  it("draws range sliders from tokens instead of the white native track", () => {
    expect(controls("input[type=\"range\"]")).toMatchObject({
      appearance: "none", border: "0", background: "transparent", "min-height": "var(--control-sm)",
    });
    expect(controls("input[type=\"range\"]::-webkit-slider-runnable-track").background).toBe("var(--border-control)");
    const thumb = controls("input[type=\"range\"]::-webkit-slider-thumb");
    expect(thumb.background).toBe("var(--accent-indicator)");
    expect(thumb.border).toBe("2px solid var(--surface-overlay)");
    // A range is not a text field: no field focus shadow, only the shared ring.
    expect(controls("input[type=\"range\"]:focus")).toMatchObject({ "box-shadow": "none" });
    expect(controls("input[type=\"range\"]:focus-visible").outline).toBe("var(--focus-ring)");
    // A disabled range loses the accent instead of keeping the enabled thumb.
    expect(controls("input[type=\"range\"]:disabled")).toMatchObject({ cursor: "not-allowed" });
    expect(controls("input[type=\"range\"]:disabled::-webkit-slider-runnable-track").background).toBe("var(--border-subtle)");
    expect(controls("input[type=\"range\"]:disabled::-webkit-slider-thumb").background).toBe("var(--text-tertiary)");
    // Forced colors hands the control back to the system.
    const forced = rulesFor("src/design/controls.css", "input[type=\"range\"]")
      .find((rule) => rule.media.includes("forced-colors"));
    expect(forced?.declarations.appearance).toBe("auto");
  });

  it("sets IPs, ports and latency in the mono face with tabular figures", () => {
    expect(roles(".vx-mono")).toEqual({ "font-family": "var(--font-mono)", "font-variant-numeric": "tabular-nums" });
    expect(controls(".vx-mono")).toEqual({});
  });

  it("keeps the sunken well for the solid material and lays a well layer over the glass on the layered one", () => {
    expect(roles(".vx-well")).toMatchObject({ background: "var(--well-fill)", "box-shadow": "var(--edge-shade)" });
    const layered = roles(':root[data-inner-material="layered"]:where(:not([data-high-contrast="true"])) .vx-well');
    expect(layered.background).toBeUndefined();
    expect(layered["box-shadow"]).toBe("inset 0 0 0 1px var(--border-subtle), var(--edge-layer-inner)");
  });

  it("leaves the fill of every well to the material, so none stays an opaque plate on the glass", () => {
    // What is no well: image placeholders, grooves, the character's stage and a disabled tile.
    const solid = new Set([".vx-latency-radar__stage", ".vx-range__track", ".vx-appearance-preview__viewport",
      ".vx-cape-field:disabled .vx-cape-choice__tile", ".vx-project-details__art", ".vx-create-project__icon", ".vx-world-row__icon",
      ".vx-world-shot", ".vx-server-row__icon"]);
    const plates: string[] = [];
    const rawLayerWells: string[] = [];
    for (const file of readdirSync("src", { recursive: true, encoding: "utf8" })) {
      if (!file.endsWith(".css")) continue;
      const normalized = file.replace(/\\/g, "/");
      parse(readFileSync(`src/${normalized}`, "utf8")).walkDecls(/^background(-color)?$/, (declaration) => {
        const selector = (declaration.parent as Rule).selector;
        if (declaration.value.includes("var(--surface-sunken)") && !solid.has(selector)) plates.push(selector);
        if (normalized !== "design/tokens.css" && declaration.value.includes("var(--layer-well)")) {
          rawLayerWells.push(`${normalized}:${selector}`);
        }
      });
    }
    expect(plates).toEqual([]);
    expect(rawLayerWells).toEqual([]);
  });

  it("wraps dialog copy with pretty", () => {
    expect(roles(".vx-dialog__header p")).toEqual({ "text-wrap": "pretty" });
    expect(roles(".vx-dialog__body p")).toEqual({ "text-wrap": "pretty" });
  });

  it("keeps the dialog heading free of a focus ring when it takes initial focus", () => {
    expect(overlays(".vx-dialog__header h2:focus")).toMatchObject({ outline: "none", "box-shadow": "none" });
  });
});
