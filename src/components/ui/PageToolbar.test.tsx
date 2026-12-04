// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { PageToolbar } from "./PageToolbar";

let root: Root;
let container: HTMLDivElement;

function render(node: ReactNode) {
  act(() => root.render(node));
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("PageToolbar", () => {
  it("renders slots in fixed DOM order: search, filters, overflow, secondary, primary", () => {
    render(
      <PageToolbar
        label="Library toolbar"
        primary={<button type="button">Create</button>}
        secondary={<button type="button">Import</button>}
        overflow={<button type="button">More</button>}
        filters={<button type="button">Filter</button>}
        search={<input aria-label="Search" />}
      />,
    );

    const toolbar = container.querySelector<HTMLElement>(".vx-page-toolbar")!;
    expect(toolbar.getAttribute("role")).toBe("toolbar");
    expect(toolbar.getAttribute("aria-label")).toBe("Library toolbar");

    const classes = Array.from(toolbar.children).map((child) => child.className);
    expect(classes).toEqual([
      "vx-page-toolbar__search",
      "vx-page-toolbar__filters",
      "vx-page-toolbar__overflow",
      "vx-page-toolbar__secondary",
      "vx-page-toolbar__primary",
    ]);
  });

  it("omits toolbar role when label is absent and omits empty slots", () => {
    render(
      <PageToolbar
        filters={<span>Loader</span>}
        primary={<button type="button">Install</button>}
      />,
    );

    const toolbar = container.querySelector<HTMLElement>(".vx-page-toolbar")!;
    expect(toolbar.hasAttribute("role")).toBe(false);
    expect(toolbar.hasAttribute("aria-label")).toBe(false);

    const classes = Array.from(toolbar.children).map((child) => child.className);
    expect(classes).toEqual([
      "vx-page-toolbar__filters",
      "vx-page-toolbar__primary",
    ]);
  });
});
