// @vitest-environment node
import { readFileSync } from "node:fs";
import { parse, type Rule } from "postcss";
import { describe, expect, it } from "vitest";

const css = readFileSync("src/design/arrive.css", "utf8");

function declarations(selector: string) {
  const found: Record<string, string>[] = [];
  parse(css).walkRules((rule: Rule) => {
    if (!rule.selectors.includes(selector)) return;
    const values: Record<string, string> = {};
    rule.walkDecls((decl) => { values[decl.prop] = decl.value; });
    found.push(values);
  });
  expect(found, selector).toHaveLength(1);
  return found[0];
}

describe("list arrival", () => {
  it("rises each row in on the motion tokens, 40 ms apart for the first eight", () => {
    const row = declarations(".vx-arrive > *");
    expect(row.animation).toBe("vx-arrive-rise calc(var(--duration-slow) * 1.5) var(--ease-out) backwards");
    expect(row["animation-delay"]).toBe("calc(var(--delay-stagger) * var(--arrive-step))");
    expect(declarations(".vx-arrive > :nth-child(n + 8)")["--arrive-step"]).toBe("7");
  });

  it("keeps only the fade on the fade tier and nothing under reduced motion, from the tier tokens", () => {
    // The rise is a token the fade and none tiers zero; none also zeroes the
    // durations, so no rule here keys the motion tier itself (R18).
    expect(css).toMatch(/from \{ opacity: 0; transform: translateY\(var\(--arrive-rise\)\); \}/);
    expect(css).not.toMatch(/data-motion-tier="(?:fade|none)"/);
    const tokens = readFileSync("src/design/tokens.css", "utf8");
    expect(tokens).toContain(":root { --arrive-rise: var(--space-3); }");
    expect(tokens).toContain(':root:is([data-motion-tier="fade"], [data-motion-tier="none"]) { --arrive-rise: 0; }');
    expect(declarations(":root:not([data-motion-tier]) .vx-arrive > *").animation).toBe("none");
  });

  it("is loaded with the design layers and used by the app's lists", () => {
    expect(readFileSync("src/main.tsx", "utf8")).toContain("import './design/arrive.css';");
    const lists: [string, RegExp][] = [
      ["src/features/library/LibraryPage.tsx", /"vx-instance-sheet vx-arrive"/],
      ["src/features/library/InstanceWorlds.tsx", /vx-worlds__list vx-arrive/],
      ["src/features/library/InstanceContent.tsx", /"vx-content-table__rows",\s+visible\.length > 0 && !searchActive && "vx-row-arrive"/],
      ["src/features/library/InstanceContent.tsx", /vx-content-table vx-resource-list vx-arrive/],
      ["src/features/library/CreateInstanceDialog.tsx", /vx-create-version-list vx-arrive/],
      ["src/features/downloads/TaskList.tsx", /"vx-task-list vx-arrive"/],
      ["src/features/downloads/TaskList.tsx", /vx-task-list--history vx-arrive/],
      ["src/features/multiplayer/ServerList.tsx", /vx-server-rail vx-arrive/],
    ];
    for (const [file, pattern] of lists) expect(readFileSync(file, "utf8"), file).toMatch(pattern);
  });

  it("fades the old cards out under the library skeleton and dissolves it over the new ones", () => {
    const page = readFileSync("src/features/library/LibraryPage.tsx", "utf8");
    expect(page).toMatch(/<LoadingSwap loading=\{Boolean\(model\.busyPath\)\} placeholder=\{<LibrarySkeleton \/>\}>/);
    expect(page).toMatch(/<LoadingStatus active=\{Boolean\(model\.busyPath\)\} visuallyHidden>/);
    // The old folder's cards stay mounted (inert, faded) until the new ones arrive.
    expect(page).not.toMatch(/model\.busyPath \? null/);
    expect(readFileSync("src/components/ui/loading-swap.css", "utf8")).toMatch(/\.vx-loading-swap\[data-loading\] > \.vx-loading-swap__content \{ opacity: 0; \}/);
  });

  it("shares the row arrival primitive between Discover and Instance Content", () => {
    const row = declarations(".vx-row-arrive > * > :not(.vx-card-glow, .vx-lattice-frame, [data-arrive-skip])");
    expect(row.animation).toBe("vx-row-arrive calc(var(--duration-slow) * 1.5) var(--ease-out) both");
    expect(row["animation-delay"]).toBe("calc(var(--delay-stagger) * var(--row-arrive-step))");
    expect(declarations(".vx-row-arrive > :nth-child(n + 8)")["--row-arrive-step"]).toBe("7");
    expect(css).toMatch(/@keyframes vx-row-arrive \{[^}]*visibility: hidden;[^}]*var\(--arrive-rise\)/s);
    const rowTransitions: string[] = [];
    const startingPointerEvents: string[] = [];
    parse(css).walkRules((rule: Rule) => {
      if (!rule.selectors.includes(".vx-row-arrive > *")) return;
      const inStarting = rule.parent?.type === "atrule" && rule.parent.name === "starting-style";
      rule.walkDecls((decl) => {
        if (inStarting && decl.prop === "pointer-events") startingPointerEvents.push(decl.value);
        else if (!inStarting && decl.prop === "transition") rowTransitions.push(decl.value);
      });
    });
    expect(rowTransitions).toHaveLength(1);
    expect(rowTransitions[0]).toMatch(/pointer-events var\(--duration-exit\) linear allow-discrete/);
    expect(startingPointerEvents).toEqual(["none"]);
    expect(declarations(".vx-row-arrive > * > *").animation).toBe("none");

    expect(readFileSync("src/features/discover/DiscoverPage.tsx", "utf8")).toMatch(/className="vx-project-grid vx-row-arrive"/);
    expect(readFileSync("src/features/library/InstanceContent.tsx", "utf8")).toMatch(/"vx-row-arrive"/);
    expect(readFileSync("src/features/discover/discover.css", "utf8")).not.toMatch(/@keyframes vx-discover-row-arrive/);
  });
});
