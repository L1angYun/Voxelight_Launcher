// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RollingDigits } from "./RollingDigits";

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
    root.render(createElement(RollingDigits, { text, animated }));
  });
}

const rolled = () => [...container.querySelectorAll<HTMLElement>('.vx-rolling-digits__char[data-rolled="true"]')];

describe("RollingDigits", () => {
  it("sets the figure in text, the sign as a smaller unit, and reads one atomic value", () => {
    const now = vi.spyOn(Date, "now");
    const markup = renderToStaticMarkup(createElement(RollingDigits, { text: "53%", animated: false }));
    expect(markup).toContain('data-animated="false"');
    expect(markup).toContain('<span class="sr-only">53%</span>');
    expect(markup).toContain('aria-hidden="true"');
    expect(markup).not.toContain("<svg");
    expect(markup.match(/class="vx-rolling-digits__char"/g)).toHaveLength(3);
    expect(markup.match(/data-unit="true"/g)).toHaveLength(1);
    expect(now).not.toHaveBeenCalled();
  });

  it("keeps digits and their separators at figure size in other locales", () => {
    const markup = renderToStaticMarkup(createElement(RollingDigits, { text: "53\u00a0%", animated: false }));
    expect(markup.match(/data-unit="true"/g)).toHaveLength(1);
    const arabic = renderToStaticMarkup(createElement(RollingDigits, { text: "\u0665\u0663\u066a", animated: false }));
    expect(arabic.match(/data-unit="true"/g)).toHaveLength(1);
  });

  it("rolls only the digits that changed since the previous readout", async () => {
    let now = 1000;
    vi.spyOn(Date, "now").mockImplementation(() => now);
    await setText("52%");
    now = 1200;
    await setText("53%");
    expect(rolled().map(node => node.textContent)).toEqual(["3"]);
    expect(rolled()[0].parentElement?.getAttribute("aria-hidden")).toBe("true");
    expect(container.querySelector(".sr-only")?.textContent).toBe("53%");

    now = 1400;
    await setText("60%");
    expect(rolled().map(node => node.textContent)).toEqual(["6", "0"]);
  });

  it("throttles rolls to one per 125 ms and still shows every value", async () => {
    let now = 1000;
    vi.spyOn(Date, "now").mockImplementation(() => now);
    await setText("41%");
    now = 1200;
    await setText("42%");
    expect(rolled()).toHaveLength(1);
    now = 1250;
    await setText("43%");
    expect(rolled()).toHaveLength(0);
    expect(container.querySelector(".sr-only")?.textContent).toBe("43%");
    now = 1400;
    await setText("44%");
    expect(rolled().map(node => node.textContent)).toEqual(["4"]);
  });

  it("never rolls when motion is off, and drops a running roll when it turns off", async () => {
    let now = 1000;
    vi.spyOn(Date, "now").mockImplementation(() => now);
    await setText("10%");
    now = 1300;
    await setText("11%");
    expect(rolled()).toHaveLength(1);
    await setText("11%", false);
    expect(rolled()).toHaveLength(0);
    now = 1600;
    await setText("12%", false);
    expect(rolled()).toHaveLength(0);
    expect(container.querySelector(".vx-rolling-digits")?.getAttribute("data-animated")).toBe("false");
  });

  it("never updates state during render", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    vi.spyOn(Date, "now").mockImplementation(() => 2000);
    await setText("50%");
    await setText("60%");
    expect(error).not.toHaveBeenCalled();
    expect(container.querySelector(".sr-only")?.textContent).toBe("60%");
  });
});
