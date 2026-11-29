import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

function read(relative: string): string {
  return readFileSync(fileURLToPath(new URL(relative, import.meta.url)), "utf8");
}

describe("launcher source styles and icons", () => {
  it("does not use the deprecated hairline alias", () => {
    const css = read("./launcher-sources.css");
    expect(css).not.toContain("var(--hairline)");
    expect(css).toContain("border: 1px solid var(--border-subtle)");
  });

  it("gives the settings group a token-based vertical rhythm", () => {
    const css = read("./launcher-sources.css");
    expect(css).toMatch(/\.vx-launcher-sources-group\s*\{[^}]*display:\s*grid;[^}]*gap:\s*var\(--space-3\)/s);
    expect(css).toMatch(/\.vx-launcher-sources-group__heading\s*\{[^}]*display:\s*flex/s);
  });

  it("sizes every new lucide icon from ICON", () => {
    const component = read("./LauncherSources.tsx");
    expect(component).toContain('from "../../design/icons"');
    expect(component).not.toMatch(/size=\{(?:15|18)\}/);
    const settings = read("../settings/GameSettings.tsx");
    expect(settings).toContain("<RefreshCw size={ICON.sm}");
    expect(settings).toContain("<Plus size={ICON.sm}");
  });
});
