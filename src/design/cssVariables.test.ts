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
  it.each([
    ["visual/character/character.css", "inset: auto var(--space-3) var(--space-3)"],
    ["design/global.css", "--vx-range-track: var(--control-groove)"],
    ["design/controls.css", "--vx-range-track: var(--control-groove)"],
    ["features/library/library-grid.css", "--vx-library-folder-icon: var(--icon-lg)"],
  ])("keeps matching Aurora geometry on shared tokens in %s", (file, declaration) => {
    expect(readFileSync(join("src", file), "utf8").includes(declaration)).toBe(true);
  });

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
  it("turns sweeps off in the calm tiers and on the reduced-motion first frame", () => {
    expect([...tokens.matchAll(/--duration-sweep: 0s;/g)].length).toBeGreaterThanOrEqual(2);
  });
});
describe("type foundations (DL-01)", () => {
  const tokens = readFileSync("src/design/tokens.css", "utf8").replace(/\r\n/g, "\n");
  const declared = (name: string) => [...tokens.matchAll(new RegExp(`${name}:\\s*([^;]+);`, "g"))].map((match) => match[1].trim());
  const composites = [...tokens.matchAll(/(--type-[\w-]+):\s*([^;]+);/g)].map((match) => [match[1], match[2]] as const);

  it("defines every line height step as whole pixels", () => {
    const steps = [...tokens.matchAll(/(--lh-[\w-]+):\s*([^;]+);/g)];
    expect(new Set(steps.map((match) => match[1]))).toEqual(new Set([
      "--lh-caption", "--lh-body", "--lh-control", "--lh-subhead", "--lh-title", "--lh-heading", "--lh-display", "--lh-code",
    ]));
    for (const [, name, value] of steps) expect(value, name).toMatch(/^\d+px$/);
    // The ratio leadings (1.25 / 1.4 / 1.6) are gone, so nothing can compute a fractional line.
    expect(tokens).not.toMatch(/--leading-[\w-]+\s*:/);
    const ratioUsers = sourceFiles("src").filter((file) => file.endsWith(".css"))
      .filter((file) => readFileSync(file, "utf8").includes("var(--leading-"));
    expect(ratioUsers).toEqual([]);
  });

  it("builds every --type-* composite on an integer step, never a ratio", () => {
    expect(composites.map(([name]) => name)).toEqual(expect.arrayContaining([
      "--type-display", "--type-heading", "--type-title", "--type-section", "--type-body", "--type-body-strong",
      "--type-control", "--type-button", "--type-label", "--type-meta", "--type-caption-strong", "--type-code",
    ]));
    for (const [name, value] of composites) expect(value, name).toMatch(/\/var\(--lh-[\w-]+\) /);
    const steps = Object.fromEntries(composites.map(([name, value]) => [name, value.match(/\/var\((--lh-[\w-]+)\)/)?.[1]]));
    expect(steps).toMatchObject({
      "--type-display": "--lh-display", "--type-heading": "--lh-heading", "--type-title": "--lh-title",
      "--type-section": "--lh-subhead", "--type-body": "--lh-body", "--type-body-strong": "--lh-control",
      "--type-control": "--lh-control", "--type-button": "--lh-control", "--type-label": "--lh-control",
      "--type-meta": "--lh-caption", "--type-caption-strong": "--lh-caption", "--type-code": "--lh-code",
    });
  });

  it("keeps the base steps and raises the CJK ones in the existing :lang rule", () => {
    expect(Object.fromEntries(["--lh-caption", "--lh-body", "--lh-control", "--lh-subhead", "--lh-title", "--lh-heading", "--lh-display"]
      .map((name) => [name, declared(name)[0]]))).toEqual({
      "--lh-caption": "18px", "--lh-body": "22px", "--lh-control": "20px", "--lh-subhead": "24px",
      "--lh-title": "28px", "--lh-heading": "36px", "--lh-display": "48px",
    });
    const cjk = tokens.match(/:root:is\(:lang\(zh\), :lang\(ja\), :lang\(ko\)\) \{([^}]*)\}/)?.[1] ?? "";
    expect(cjk).toMatch(/--lh-caption: 20px;/);
    expect(cjk).toMatch(/--lh-control: 22px;/);
    expect(cjk).toMatch(/--lh-heading: 38px;/);
    expect(cjk).toMatch(/--lh-display: 52px;/);
    expect(cjk).not.toMatch(/--lh-(?:body|subhead|title|prose|matrix):/);
  });

  it("keeps the two weights in use and no unused Medium step", () => {
    expect(declared("--weight-regular")).toEqual(["400"]);
    expect(declared("--weight-medium")).toEqual([]);
    expect(declared("--weight-strong")).toEqual(["600"]);
    const weights = Object.fromEntries(composites.map(([name, value]) => [name, value.split(" ")[0]]));
    for (const name of ["--type-button", "--type-caption-strong", "--type-body-strong", "--type-section", "--type-title", "--type-heading", "--type-display"])
      expect(weights[name], name).toBe("var(--weight-strong)");
    for (const name of ["--type-body", "--type-control", "--type-label", "--type-meta", "--type-code"])
      expect(weights[name], name).toBe("var(--weight-regular)");
    const used = sourceFiles("src").filter((file) => file.endsWith(".css") && !file.endsWith("tokens.css"))
      .filter((file) => readFileSync(file, "utf8").includes("var(--weight-medium)"));
    expect(used).toEqual([]);
  });
});
