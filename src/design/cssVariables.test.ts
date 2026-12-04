import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

function sourceFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return sourceFiles(path);
    return /\.(css|tsx?)$/.test(entry.name) && !/\.test\./.test(entry.name) ? [path] : [];
  });
}

describe("CSS custom properties", () => {
  it("never reads a variable without a fallback that nothing defines", () => {
    const files = sourceFiles("src");
    const defined = new Set<string>();
    const used = new Map<string, string>();
    for (const file of files) {
      const text = readFileSync(file, "utf8");
      for (const match of text.matchAll(/(--[A-Za-z0-9_-]+)\s*:/g)) defined.add(match[1]);
      // Variables set from script (style objects, setProperty) count as defined.
      for (const match of text.matchAll(/["'](--[A-Za-z0-9_-]+)["']/g)) defined.add(match[1]);
      if (file.endsWith(".css")) {
        for (const match of text.matchAll(/var\(\s*(--[A-Za-z0-9_-]+)\s*\)/g)) {
          if (!used.has(match[1])) used.set(match[1], file);
        }
      }
    }
    const missing = [...used].filter(([name]) => !defined.has(name)).map(([name, file]) => `${name} in ${file}`);
    expect(missing).toEqual([]);
  });
});

describe("combined effect system tokens", () => {
  const tokens = readFileSync("src/design/tokens.css", "utf8").replace(/\r\n/g, "\n");
  it("defines the card lattice step and the sweep duration", () => {
    expect(tokens).toMatch(/--lattice-pitch-card:\s*var\(--space-2\);/);
    expect(tokens).toMatch(/--duration-sweep:\s*360ms;/);
  });
  it("turns sweeps off wherever the calm tiers turn the theme wave off", () => {
    const waveOff = [...tokens.matchAll(/--duration-theme-wave: 0s;\n(\s*)(.*)/g)];
    expect(waveOff.length).toBeGreaterThanOrEqual(2);
    for (const match of waveOff) expect(match[2]).toBe("--duration-sweep: 0s;");
  });
});
