// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse } from "postcss";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { FluidActionTray, sumSelectedBytes } from "./FluidActionTray";

let container: HTMLDivElement;
let root: Root;

describe("FluidActionTray", () => {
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

  it("reveals the batch actions with opacity only, never a slide", () => {
    const sheet = parse(readFileSync("src/components/ui/fluid-action-tray.css", "utf8"), { from: "fluid-action-tray.css" });
    const transitions: string[] = [];
    const transforms: string[] = [];
    sheet.walkRules(rule => {
      if (!rule.selectors.some(selector => selector.includes(".vx-resource-batch__actions"))) return;
      rule.walkDecls("transition", declaration => { transitions.push(declaration.value); });
      rule.walkDecls("transform", declaration => { transforms.push(declaration.value); });
    });
    expect(transitions).toContain("opacity var(--duration-fast) var(--ease-out)");
    expect(transitions.every(value => value === "none" || !value.includes("transform"))).toBe(true);
    expect(transforms).toEqual([]);
  });

  it("parks the Library tray at the bottom as one 56 px bar without a slide", () => {
    const sheet = parse(readFileSync("src/components/ui/fluid-action-tray.css", "utf8"), { from: "fluid-action-tray.css" });
    const declarations = new Map<string, string>();
    sheet.walkRules(".vx-fluid-tray--sticky", (rule) => {
      rule.walkDecls((declaration) => {
        declarations.set(declaration.prop, declaration.value);
      });
    });
    expect(declarations.get("position")).toBe("sticky");
    expect(declarations.get("inset-block-end")).toBe("var(--space-4)");
    expect(declarations.get("min-block-size")).toBe("var(--row-lg)");
    expect(declarations.get("border-radius")).toBe("var(--radius-md)");
    expect([...declarations.keys()]).not.toContain("transform");
  });

  it("sums finite positive sizes accurately", () => {
    expect(sumSelectedBytes([{ size: 1024 }, { size: 2048 }, { size: Number.NaN }, { size: -10 }, {}])).toBe(3072);
    expect(sumSelectedBytes([])).toBe(0);
  });

  it("toggles size pill and aria-hidden actions across empty and active states", async () => {
    await act(async () => {
      root.render(
        createElement(
          FluidActionTray,
          { empty: true, statusText: "Select files", sizeLabel: "3 KiB" },
          createElement("button", { type: "button" }, "Delete"),
        ),
      );
    });

    const tray = container.querySelector<HTMLElement>(".vx-resource-batch")!;
    expect(tray.dataset.empty).toBe("true");
    expect(container.querySelector('[role="status"]')?.textContent).toBe("Select files");
    expect(container.querySelector(".vx-fluid-tray__size")).toBeNull();
    expect(container.querySelector(".vx-resource-batch__actions")?.getAttribute("aria-hidden")).toBe("true");

    await act(async () => {
      root.render(
        createElement(
          FluidActionTray,
          { empty: false, statusText: "2 files selected", sizeLabel: "3 KiB" },
          createElement("button", { type: "button" }, "Delete"),
        ),
      );
    });

    expect(tray.dataset.empty).toBe("false");
    expect(container.querySelector(".vx-fluid-tray__size")?.textContent).toBe("3 KiB");
    expect(container.querySelector(".vx-resource-batch__actions")?.hasAttribute("aria-hidden")).toBe(false);
  });
});
