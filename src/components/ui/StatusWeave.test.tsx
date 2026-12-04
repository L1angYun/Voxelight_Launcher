// @vitest-environment jsdom
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { StatusWeave, type StatusWeaveKind } from "./StatusWeave";

const KINDS: readonly StatusWeaveKind[] = ["ready", "paused", "downloading", "error", "running"];

describe("StatusWeave", () => {
  it("renders distinct 4x4 geometric lattice cells for each status without relying on color", () => {
    const signatures = new Set<string>();
    for (const kind of KINDS) {
      const html = renderToStaticMarkup(<StatusWeave status={kind} />);
      expect(html).toContain('aria-hidden="true"');
      expect(html).toContain('width="12" height="12" shape-rendering="crispEdges"');
      expect(html).toContain(`data-weave-status="${kind}"`);
      const coords = [...html.matchAll(/x="(\d+)" y="(\d+)"/g)]
        .map((match) => `${match[1]},${match[2]}`)
        .join(";");
      expect(coords.length).toBeGreaterThan(0);
      expect(signatures.has(coords)).toBe(false);
      signatures.add(coords);
    }
    expect(signatures.size).toBe(KINDS.length);
  });
});
