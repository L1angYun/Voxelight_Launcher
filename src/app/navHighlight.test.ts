// @vitest-environment node
import { readFileSync } from "node:fs";
import { parse, type AtRule, type Node } from "postcss";
import { describe, expect, it } from "vitest";

describe("floating nav highlight", () => {
  it("shows only the lens on the destination while the lens is still moving", () => {
    const rules: { media: string | null; transparent: boolean }[] = [];
    parse(readFileSync("src/app/shell.css", "utf8")).walkRules((rule) => {
      if (!rule.selectors.includes('.vx-floating-nav[data-motion-settled="false"] .vx-floating-nav__item.is-active')) return;
      let media: string | null = null;
      for (let parent: Node["parent"] = rule.parent; parent; parent = parent.parent) {
        if (parent.type === "atrule" && (parent as AtRule).name === "media") { media = (parent as AtRule).params; break; }
      }
      rules.push({ media, transparent: rule.nodes.some((node) => node.type === "decl" && node.prop === "background-color" && node.value === "transparent") });
    });
    // Outside the hover media query, and more specific than `.is-hovered:hover`, so the
    // pointer's hover fill never shows as a second highlight under the travelling lens.
    expect(rules).toEqual([{ media: null, transparent: true }]);
  });
});
