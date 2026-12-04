// @vitest-environment node
import { readFileSync } from "node:fs";
import { parse, type AtRule, type Node } from "postcss";
import { describe, expect, it } from "vitest";

// A checkbox stretched to the full form width pushes its label out of the
// dialog (the modpack dialog showed an empty framed bar and a scrollbar).
describe("form layout rules", () => {
  it("never stretches checkboxes or radios when fields fill a form", () => {
    const offenders: string[] = [];
    for (const file of ["src/design/surfaces.css", "src/design/global.css"]) {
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
const base = (selector: string) => Object.assign({}, ...rulesFor("src/design/global.css", selector)
  .filter((rule) => !rule.media).map((rule) => rule.declarations)) as Record<string, string>;

describe("shared field states", () => {
  it("dims every disabled field, including checkboxes and radios", () => {
    for (const selector of ["input:disabled", "select:disabled", "textarea:disabled"]) {
      expect(base(selector)).toMatchObject({ opacity: "var(--opacity-disabled)", cursor: "not-allowed" });
    }
  });

  it("draws range sliders from tokens instead of the white native track", () => {
    expect(base("input[type=\"range\"]")).toMatchObject({ appearance: "none", border: "0", background: "transparent" });
    expect(base("input[type=\"range\"]::-webkit-slider-runnable-track").background).toBe("var(--border-control)");
    expect(base("input[type=\"range\"]::-webkit-slider-thumb").background).toBe("var(--accent-indicator)");
    // A range is not a text field: no field focus shadow, only the shared ring.
    expect(base("input[type=\"range\"]:focus")).toMatchObject({ "box-shadow": "none" });
    expect(base("input[type=\"range\"]:focus-visible").outline).toBe("var(--focus-ring)");
    // Forced colors hands the control back to the system.
    const forced = rulesFor("src/design/global.css", "input[type=\"range\"]").find((rule) => rule.media.includes("forced-colors"));
    expect(forced?.declarations.appearance).toBe("auto");
  });

  it("sets IPs, ports and latency in the mono face with tabular figures", () => {
    expect(base(".vx-mono")).toEqual({ "font-family": "var(--font-mono)", "font-variant-numeric": "tabular-nums" });
  });

  it("keeps the dialog heading free of a focus ring when it takes initial focus", () => {
    expect(base(".vx-dialog__header h2:focus").outline).toBe("none");
  });
});
