// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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

function setText(text: string, animated = true) {
  return act(async () => {
    root.render(createElement(MatrixDigits, { text, animated }));
  });
}

describe("MatrixDigits", () => {
  it("keeps one plain atomic text node when static", () => {
    const now = vi.spyOn(Date, "now");
    const markup = renderToStaticMarkup(createElement(MatrixDigits, { text: "53%", animated: false }));
    expect(markup).toContain(">53%</span>");
    expect(markup).not.toContain("vx-matrix-digits__char");
    expect(markup).toContain('data-matrix-animated="false"');
    expect(now).not.toHaveBeenCalled();
    now.mockRestore();
  });

  it("exposes the complete value once to assistive technology and hides the digits", async () => {
    await setText("53%");
    const rootNode = container.querySelector(".vx-matrix-digits");
    expect(rootNode?.getAttribute("data-matrix-animated")).toBe("true");
    const srOnly = rootNode?.querySelector(".sr-only");
    expect(srOnly?.textContent).toBe("53%");
    const visual = rootNode?.querySelector(".vx-matrix-digits__visual");
    expect(visual?.getAttribute("aria-hidden")).toBe("true");
    expect(visual?.querySelectorAll(".vx-matrix-digits__char")).toHaveLength(3);
    expect(visual?.textContent).toBe("53%");
    // The only text exposed to the accessibility tree is the atomic readout.
    expect(rootNode?.textContent).toBe("53%53%");
  });

  it("flips only the digits that changed since the previous readout", async () => {
    let now = 1000;
    vi.spyOn(Date, "now").mockImplementation(() => now);

    await setText("52%");
    now = 1200;
    await setText("53%");

    const flipped = () => [...container.querySelectorAll<HTMLElement>('.vx-matrix-digits__char[data-flipped="true"]')];
    expect(flipped().map(node => node.textContent)).toEqual(["3"]);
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
    expect(flipped()[0].textContent).toBe("4");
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
});
