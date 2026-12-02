import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const flutedCss = readFileSync(join(process.cwd(), "src/components/ui/fluted-surface.css"), "utf8");

describe("fluted-surface styles", () => {
  it("uses zero backdrop-filter declarations and isolates repeating ridges cleanly", () => {
    expect(flutedCss).not.toMatch(/backdrop-filter/);
    expect(flutedCss).toContain(".vx-fluted-accent");
    expect(flutedCss).toContain("repeating-linear-gradient");
  });
});
