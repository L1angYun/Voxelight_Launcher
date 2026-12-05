// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DOTO_ADVANCE_CELLS, DOTO_GLYPHS, DOTO_GRID_HEIGHT } from "../../visual/lattice/dotoCells";
import { type MatrixReadoutSize } from "../../visual/lattice/grammar";
import { MatrixDigits } from "./MatrixDigits";

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

function setText(text: string, animated = true, size: MatrixReadoutSize = "md") {
  return act(async () => {
    root.render(createElement(MatrixDigits, { text, animated, size }));
  });
}

function glyphCount(char: string) {
  return (DOTO_GLYPHS as Record<string, readonly (readonly [number, number])[]>)[char].length;
}

function rectCount(element: Element | null) {
  return element?.querySelectorAll("rect").length ?? 0;
}

describe("MatrixDigits", () => {
  it("draws the same static SVG grid for calm tiers while keeping one text readout", () => {
    const now = vi.spyOn(Date, "now");
    const markup = renderToStaticMarkup(createElement(MatrixDigits, { text: "53%", animated: false }));
    expect(markup).toContain('data-matrix="true"');
    expect(markup).toContain('data-matrix-animated="false"');
    expect(markup).toContain('data-size="md"');
    expect(markup).toContain('<span class="sr-only">53%</span>');
    expect(markup.match(/class="vx-matrix-digits__glyph"/g)).toHaveLength(3);
    expect(markup.match(/<rect/g)).toHaveLength(glyphCount("5") + glyphCount("3") + glyphCount("%"));
    expect(markup).not.toContain('<span class="vx-matrix-digits__fallback">53%</span>');
    expect(now).not.toHaveBeenCalled();
    now.mockRestore();
  });

  it("draws the large downloads readout on the 4 px pitch and a 32 px block", () => {
    const markup = renderToStaticMarkup(createElement(MatrixDigits, { text: "53%", animated: false, size: "lg" }));
    expect(markup).toContain('data-size="lg"');
    // A glyph is six cells wide and eight tall; 4 px pitch gives 24 x 32.
    expect(markup.match(/viewBox="0 0 24 32"/g)).toHaveLength(3);
    expect(markup.match(/width="24"/g)).toHaveLength(3);
    expect(markup.match(/height="32"/g)).toHaveLength(3);
    expect(markup.match(/class="vx-matrix-digits__glyph"/g)).toHaveLength(3);
  });

  it("exposes the complete value once to assistive technology and hides the dot grid", async () => {
    await setText("53%");
    const rootNode = container.querySelector(".vx-matrix-digits");
    expect(rootNode?.getAttribute("data-matrix")).toBe("true");
    expect(rootNode?.getAttribute("data-matrix-animated")).toBe("true");
    const srOnly = rootNode?.querySelector(".sr-only");
    expect(srOnly?.textContent).toBe("53%");
    const visual = rootNode?.querySelector(".vx-matrix-digits__visual");
    expect(visual?.getAttribute("aria-hidden")).toBe("true");
    expect(visual?.querySelectorAll(".vx-matrix-digits__char")).toHaveLength(3);
    expect(visual?.querySelectorAll(".vx-matrix-digits__glyph")).toHaveLength(3);
    // The visible SVG carries no text, so the accessibility tree has exactly
    // one "53%" and no duplicate digits.
    expect(rootNode?.textContent).toBe("53%");
    const counts = [...visual!.querySelectorAll(".vx-matrix-digits__glyph")].map(rectCount);
    expect(counts).toEqual([glyphCount("5"), glyphCount("3"), glyphCount("%")]);
  });

  it("flips only the digits that changed since the previous readout", async () => {
    let now = 1000;
    vi.spyOn(Date, "now").mockImplementation(() => now);

    await setText("52%");
    now = 1200;
    await setText("53%");

    const flipped = () => [...container.querySelectorAll<HTMLElement>('.vx-matrix-digits__char[data-flipped="true"]')];
    expect(flipped().map(node => node.dataset.glyph)).toEqual(["3"]);
    expect(flipped()[0].parentElement?.getAttribute("aria-hidden")).toBe("true");
    expect(container.querySelector(".sr-only")?.textContent).toBe("53%");
  });

  it("throttles flips to one per 125 ms and never reads the clock during render", async () => {
    let now = 1000;
    const clock = vi.spyOn(Date, "now").mockImplementation(() => now);

    await setText("41%");
    now = 1200;
    await setText("42%");
    const flipped = () => container.querySelectorAll('.vx-matrix-digits__char[data-flipped="true"]');
    expect(flipped()).toHaveLength(1);

    // 50 ms after the flip: the value updates, but no second animation starts.
    now = 1250;
    await setText("43%");
    expect(flipped()).toHaveLength(0);
    expect(container.querySelector(".sr-only")?.textContent).toBe("43%");

    // Past the throttle window again: the new digit may flip.
    now = 1400;
    await setText("44%");
    expect(flipped()).toHaveLength(1);
    expect((flipped()[0] as HTMLElement).dataset.glyph).toBe("4");
    expect(clock.mock.calls.length).toBeGreaterThan(0);
  });

  it("never updates state or reads the clock while rendering a text change", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    const now = vi.spyOn(Date, "now").mockImplementation(() => 2000);
    await setText("50%");
    now.mockClear();
    await setText("60%");
    expect(error).not.toHaveBeenCalled();
    expect(container.querySelector(".sr-only")?.textContent).toBe("60%");
    // The clock read belongs to the effect that throttles the flip.
    expect(now).toHaveBeenCalled();
    error.mockRestore();
  });

  it("keeps the identical SVG geometry when motion is disabled", async () => {
    await setText("53%");
    const read = () => [...container.querySelectorAll(".vx-matrix-digits__glyph rect")]
      .map(rect => ["x", "y", "width", "height", "fill"].map(name => rect.getAttribute(name)));
    const animated = read();
    await setText("53%", false);
    expect(container.querySelector(".vx-matrix-digits")?.getAttribute("data-matrix-animated")).toBe("false");
    expect(read()).toEqual(animated);
  });

  it("falls back to the real string for glyphs outside Doto's ASCII cell set", async () => {
    await setText("٥٣٪");
    const rootNode = container.querySelector(".vx-matrix-digits");
    expect(rootNode?.getAttribute("data-matrix")).toBe("false");
    expect(rootNode?.getAttribute("data-matrix-animated")).toBe("false");
    expect(rootNode?.querySelector(".vx-matrix-digits__glyph")).toBeNull();
    expect(rootNode?.querySelector(".vx-matrix-digits__fallback")?.textContent).toBe("٥٣٪");
    expect(rootNode?.querySelector(".sr-only")?.textContent).toBe("٥٣٪");
  });

  // The reviewed per-DPR table: dot and pitch in device pixels. Both sizes
  // keep exactly one device pixel of gap in every cell.
  it.each([
    { size: "md" as const, dpr: 1, pitchDp: 3, dotDp: 2 },
    { size: "md" as const, dpr: 1.25, pitchDp: 4, dotDp: 3 },
    { size: "md" as const, dpr: 1.5, pitchDp: 5, dotDp: 4 },
    { size: "md" as const, dpr: 2, pitchDp: 6, dotDp: 5 },
    { size: "lg" as const, dpr: 1, pitchDp: 4, dotDp: 3 },
    { size: "lg" as const, dpr: 1.25, pitchDp: 5, dotDp: 4 },
    { size: "lg" as const, dpr: 1.5, pitchDp: 6, dotDp: 5 },
    { size: "lg" as const, dpr: 2, pitchDp: 8, dotDp: 7 },
  ])("keeps a one device-pixel gap at DPR $dpr for size $size", async ({ size, dpr, pitchDp, dotDp }) => {
    const original = Object.getOwnPropertyDescriptor(window, "devicePixelRatio");
    Object.defineProperty(window, "devicePixelRatio", { configurable: true, get: () => dpr });
    const host = document.createElement("div");
    document.body.append(host);
    const local = createRoot(host);
    try {
      await act(async () => local.render(createElement(MatrixDigits, { text: "5", size })));
      const rootNode = host.querySelector(".vx-matrix-digits");
      expect(rootNode?.getAttribute("data-size")).toBe(size);
      const svg = host.querySelector<SVGSVGElement>(".vx-matrix-digits__glyph")!;
      const pitch = pitchDp / dpr;
      expect(svg.getAttribute("shape-rendering")).toBe("crispEdges");
      expect(svg.getAttribute("viewBox")).toBe(`0 0 ${DOTO_ADVANCE_CELLS * pitch} ${DOTO_GRID_HEIGHT * pitch}`);
      expect(svg.getAttribute("width")).toBe(String(DOTO_ADVANCE_CELLS * pitch));
      expect(svg.getAttribute("height")).toBe(String(DOTO_GRID_HEIGHT * pitch));
      const rects = [...svg.querySelectorAll("rect")];
      expect(rects).toHaveLength(glyphCount("5"));
      expect(rects[0].getAttribute("fill")).toBe("currentColor");

      for (const rect of rects) {
        expect(Number(rect.getAttribute("width")) * dpr).toBeCloseTo(dotDp, 6);
        expect(Number(rect.getAttribute("height")) * dpr).toBeCloseTo(dotDp, 6);
      }
      // The first five cells are row 0 of "5"; adjacent columns keep exactly
      // one device pixel of gap instead of sharing or overlapping an edge.
      for (let index = 1; index < 5; index += 1) {
        const previous = Number(rects[index - 1].getAttribute("x")) * dpr;
        const current = Number(rects[index].getAttribute("x")) * dpr;
        expect(current - previous).toBeCloseTo(pitchDp, 6);
        expect(current - previous - dotDp).toBeCloseTo(1, 6);
      }
    } finally {
      act(() => local.unmount());
      host.remove();
      if (original) Object.defineProperty(window, "devicePixelRatio", original);
      else Reflect.deleteProperty(window, "devicePixelRatio");
    }
  });
});
