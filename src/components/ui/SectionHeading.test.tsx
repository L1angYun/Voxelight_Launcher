// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { SectionHeading } from "./SectionHeading";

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

describe("SectionHeading", () => {
  it("renders title, count (including zero), description, actions, rule, and variant", () => {
    render(
      <SectionHeading
        id="mods-heading"
        as="h3"
        variant="overline"
        rule="below"
        title="Installed mods"
        count={0}
        description="Managed inside the instance folder"
        actions={<button type="button">Add</button>}
        className="extra-heading"
      />,
    );

    const rootEl = container.querySelector<HTMLElement>(".vx-section-heading")!;
    expect(rootEl.classList.contains("extra-heading")).toBe(true);
    expect(rootEl.dataset.variant).toBe("overline");
    expect(rootEl.dataset.rule).toBe("below");

    const titleGroup = rootEl.querySelector(".vx-section-heading__title-group")!;
    const heading = titleGroup.querySelector("h3.vx-section-heading__title")!;
    expect(heading.id).toBe("mods-heading");
    expect(heading.textContent).toBe("Installed mods");

    const count = titleGroup.querySelector(".vx-section-heading__count")!;
    expect(count.textContent).toBe("0");

    const actions = rootEl.querySelector(".vx-section-heading__actions")!;
    expect(actions.querySelector("button")?.textContent).toBe("Add");

    const description = rootEl.querySelector("p.vx-section-heading__description")!;
    expect(description.textContent).toBe("Managed inside the instance folder");
  });

  it("renders a native legend root when as='legend' inside a fieldset", () => {
    render(
      <fieldset>
        <SectionHeading
          id="java-legend"
          as="legend"
          title="Java runtime"
          count={3}
          description="Select JVM binary"
          actions={<button type="button">Detect</button>}
        />
        <input aria-label="Memory" />
      </fieldset>,
    );

    const fieldset = container.querySelector("fieldset")!;
    const legend = fieldset.querySelector(":scope > legend.vx-section-heading");
    expect(legend).not.toBeNull();
    expect(legend?.id).toBe("java-legend");
    expect(legend?.querySelector(".vx-section-heading__title")?.textContent).toBe("Java runtime");
    expect(legend?.querySelector(".vx-section-heading__count")?.textContent).toBe("3");
    expect(legend?.querySelector(".vx-section-heading__description")?.textContent).toBe("Select JVM binary");
    expect(legend?.querySelector(".vx-section-heading__actions button")?.textContent).toBe("Detect");
  });

  it("defaults to h2, rule='none', variant='default' and omits optional slots", () => {
    render(<SectionHeading title="General" />);

    const rootEl = container.querySelector<HTMLElement>(".vx-section-heading")!;
    expect(rootEl.dataset.rule).toBe("none");
    expect(rootEl.dataset.variant).toBe("default");
    expect(rootEl.querySelector("h2.vx-section-heading__title")?.textContent).toBe("General");
    expect(rootEl.querySelector(".vx-section-heading__count")).toBeNull();
    expect(rootEl.querySelector(".vx-section-heading__actions")).toBeNull();
    expect(rootEl.querySelector(".vx-section-heading__description")).toBeNull();
  });
});
