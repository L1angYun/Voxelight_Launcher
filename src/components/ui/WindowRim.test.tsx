// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse } from "postcss";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { WindowRim } from "./WindowRim";

let container: HTMLDivElement;
let root: Root;

describe("WindowRim", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("exposes quietMode state cleanly while staying aria-hidden", async () => {
    await act(async () => {
      root.render(createElement(WindowRim, { quietMode: "unfocused", pulseKey: 0 }));
    });
    const rim = container.querySelector<HTMLElement>(".vx-window-rim")!;
    expect(rim).not.toBeNull();
    expect(rim.getAttribute("aria-hidden")).toBe("true");
    expect(rim.dataset.quiet).toBe("unfocused");
    expect(container.querySelector(".vx-window-rim__pulse")).toBeNull();
  });

  it("mounts the bottom completion sweep only when pulseKey > 0 and quietMode is none", async () => {
    await act(async () => {
      root.render(createElement(WindowRim, { quietMode: "none", pulseKey: 2 }));
    });
    const pulse = container.querySelector<HTMLElement>(".vx-window-rim__pulse");
    expect(pulse).not.toBeNull();
    expect(pulse?.dataset.pulsing).toBe("true");

    await act(async () => {
      root.render(createElement(WindowRim, { quietMode: "running", pulseKey: 2 }));
    });
    expect(container.querySelector(".vx-window-rim__pulse")).toBeNull();

    await act(async () => {
      root.render(createElement(WindowRim, { quietMode: "unfocused", pulseKey: 2 }));
    });
    expect(container.querySelector(".vx-window-rim__pulse")).toBeNull();
  });

  it("hides the rim while scenic mode is active and sweeps with --duration-sweep", async () => {
    await act(async () => {
      root.render(createElement("div", null,
        createElement("div", { className: "vx-app-body", "data-scenic": "true" }),
        createElement(WindowRim, { quietMode: "none", pulseKey: 1 }),
      ));
    });
    expect(container.querySelector(".vx-window-rim")).not.toBeNull();
    const css = readFileSync("src/components/ui/window-rim.css", "utf8");
    expect(css).not.toContain("--duration-theme-wave");
    expect(css).not.toContain('data-motion="static"');
    const sheet = parse(css, { from: "window-rim.css" });
    let opacity = "";
    let sweepAnimation = "";
    sheet.walkRules((rule) => {
      if (rule.selectors?.some((selector) => selector.trim() === '.vx-app-body[data-scenic="true"] ~ .vx-window-rim')) {
        rule.walkDecls((declaration) => {
          if (declaration.prop === "opacity") opacity = declaration.value;
        });
      }
      if (rule.selectors?.some((selector) => selector.trim() === '.vx-window-rim__pulse[data-pulsing="true"]')) {
        rule.walkDecls((declaration) => {
          if (declaration.prop === "animation") sweepAnimation = declaration.value;
        });
      }
    });
    expect(opacity).toBe("0");
    expect(sweepAnimation).toContain("--duration-sweep");
  });
});
