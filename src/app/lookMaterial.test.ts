// SPDX-License-Identifier: GPL-3.0-only
import { readFileSync } from "node:fs";
import postcss from "postcss";
import { describe, expect, it } from "vitest";
import { DRAWER_BANDS, LIGHT_GLASS, LIGHT_SCRIM, MENU_TINT, PANEL_MATERIAL } from "./lookMaterial";

describe("look switches", () => {
  it("default to the deep light glass and frosted content panels", () => {
    expect(LIGHT_GLASS).toBe("deep");
    expect(PANEL_MATERIAL).toBe("frosted");
  });

  it("keep today's look for the open rc.2 questions until the owner picks", () => {
    expect(DRAWER_BANDS).toBe("panel");
    expect(LIGHT_SCRIM).toBe("cream");
    expect(MENU_TINT).toBe("adaptive");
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

  it("keep more panel colour over a photo", () => {
    const css = readFileSync("src/design/panel-material.css", "utf8");
    expect(css).toMatch(/\.vx-app-body:has\(> \.vx-app-background\[data-visible="true"\]\) \{ --vx-panel-frost: 90%; \}/);
  });
});
