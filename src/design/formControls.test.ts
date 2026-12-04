// @vitest-environment node
import { readFileSync } from "node:fs";
import { parse } from "postcss";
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
