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
      root.render(createElement(WindowRim, { quietMode: "unfocused" }));
    });
    const rim = container.querySelector<HTMLElement>(".vx-window-rim")!;
    expect(rim).not.toBeNull();
    expect(rim.getAttribute("aria-hidden")).toBe("true");
    expect(rim.dataset.quiet).toBe("unfocused");
    expect(container.querySelector(".vx-window-rim__pulse")).toBeNull();
  });

  it("never renders the removed completion pulse on a quiet or normal rim", async () => {
    await act(async () => {
      root.render(createElement(WindowRim, { quietMode: "none" }));
    });
    expect(container.querySelector(".vx-window-rim__pulse")).toBeNull();
    await act(async () => {
      root.render(createElement(WindowRim, { quietMode: "running" }));
    });
    expect(container.querySelector(".vx-window-rim__pulse")).toBeNull();
  });

  it("hides the rim while scenic mode is active", async () => {
    await act(async () => {
      root.render(createElement("div", null,
        createElement("div", { className: "vx-app-body", "data-scenic": "true" }),
        createElement(WindowRim, { quietMode: "none" }),
      ));
    });
    expect(container.querySelector(".vx-window-rim")).not.toBeNull();
    expect(container.querySelector(".vx-window-rim__pulse")).toBeNull();
    const sheet = parse(readFileSync("src/components/ui/window-rim.css", "utf8"), { from: "window-rim.css" });
    let opacity = "";
    sheet.walkRules((rule) => {
      if (!rule.selectors?.some((selector) => selector.trim() === '.vx-app-body[data-scenic="true"] ~ .vx-window-rim')) return;
      rule.walkDecls((declaration) => {
        if (declaration.prop === "opacity") opacity = declaration.value;
      });
    });
    expect(opacity).toBe("0");
  });
});
