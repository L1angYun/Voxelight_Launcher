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
    // Game folders follow PCL (owner, 2026-12-05): Settings no longer lists or rescans
    // them; the Library folder rail (L-05) owns the add and rescan actions, and its
    // icons use the same ICON scale as the rest of the launcher.
    const settings = read("../settings/GameSettings.tsx");
    expect(settings).not.toMatch(/size=\{(?:15|18)\}/);
    const rail = read("./LibraryRail.tsx");
    expect(rail).toContain('from "../../design/icons"');
    expect(rail).not.toMatch(/size=\{(?:15|18)\}/);
    for (const icon of ["FolderPlus", "FolderInput", "PackageOpen"]) {
      expect(rail).toContain(icon);
    }
  });
});
