// SPDX-License-Identifier: GPL-3.0-only
import { readFileSync } from "node:fs";
import postcss from "postcss";
import { describe, expect, it } from "vitest";
import { LIGHT_GLASS, PANEL_MATERIAL } from "./lookMaterial";

describe("look switches", () => {
  it("keep today's look until one is chosen", () => {
    expect(LIGHT_GLASS).toBe("soft");
    expect(PANEL_MATERIAL).toBe("solid");
  });

  it("deepen only the light glass", () => {
    const tokens = postcss.parse(readFileSync("src/design/tokens.css", "utf8"));
    const deep: string[] = [];
    tokens.walkRules(rule => {
      if (rule.selector.includes('[data-light-glass="deep"]')) deep.push(rule.selector);
    });
    expect(deep).toEqual(['[data-theme="light"][data-light-glass="deep"]']);
  });

  it("frost the content panels only while full glass runs", () => {
    const css = postcss.parse(readFileSync("src/design/panel-material.css", "utf8"));
    const frosted: string[] = [];
    css.walkDecls("backdrop-filter", decl => {
      const rule = decl.parent as postcss.Rule;
      frosted.push(rule.selector);
      const media = rule.parent as postcss.AtRule;
      expect(media.type).toBe("atrule");
      expect(media.params).toContain("prefers-reduced-transparency: no-preference");
      expect(media.params).toContain("forced-colors: none");
    });
    expect(frosted).toHaveLength(1);
    expect(frosted[0]).toContain('[data-panel-material="frosted"][data-effects="full"]');
    expect(frosted[0]).toContain('[data-reduced-transparency="true"], [data-high-contrast="true"]');
    expect(frosted[0]).toContain('.vx-glass-provider[data-glass-mode="full"]');
  });
});
