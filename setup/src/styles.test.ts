// @vitest-environment node
// SPDX-License-Identifier: GPL-3.0-only
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const css = readFileSync(fileURLToPath(new URL("./setup.css", import.meta.url)), "utf8");

describe("setup visual contract", () => {
  it("paints the launcher's 22px / 0.7px dotted lattice behind the card", () => {
    expect(css).toMatch(/background-color:\s*var\(--world-ink\)/);
    expect(css).toMatch(/var\(--lattice-dot-macro\) 0\.7px/);
    expect(css).toMatch(/background-size:\s*var\(--lattice-pitch-snap\) var\(--lattice-pitch-snap\)/);
    expect(css).not.toMatch(/mask-image:\s*radial-gradient/);
    expect(css).toMatch(/\.vx-setup-card \{[\s\S]*?width: min\(100%, 680px\)/);
    expect(css).toMatch(/\.vx-setup-chrome__bar \{[\s\S]*?width: min\(100%, 680px\)/);
  });

  it("shares the window close colours and keeps the license icon spacing on the scale", () => {
    expect(css).toMatch(/\.vx-setup-chrome__close:hover[^{]*\{[^}]*color: var\(--text-on-danger\);[^}]*background: var\(--danger-fill\)/);
    expect(css).toMatch(/\.vx-setup-link \{[^}]*gap: var\(--space-1\)/);
  });

  it("suppresses focus rings on step headings while leaving the global control ring alone", () => {
    expect(css).toMatch(/\.vx-setup-heading h1:focus[^{]*\{[^}]*outline:\s*none/);
    expect(css).not.toMatch(/\.vx-setup-heading h1[^{]*\{[^}]*outline:\s*2px/);
  });

  it("keeps the options card compact enough for its third row at 760x500", () => {
    expect(css).toMatch(/\.vx-setup-card \{[\s\S]*?padding: var\(--space-4\) var\(--space-5\)/);
    expect(css).toMatch(/\.vx-setup-body \{[\s\S]*?gap: var\(--space-2\)/);
    expect(css).toMatch(/\.vx-setup-option \{[\s\S]*?padding: var\(--space-2\) var\(--space-3\)/);
    expect(css).toMatch(/\.vx-setup-option__copy span \{[^}]*font: var\(--type-meta\)/);
    expect(css).toMatch(/\.vx-setup-summary \{[^}]*padding: var\(--space-2\) var\(--space-3\)/);
  });
});
