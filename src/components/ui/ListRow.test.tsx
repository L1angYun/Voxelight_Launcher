// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ListRow } from "./ListRow";

let root: Root;
let container: HTMLDivElement;

function render(node: ReactNode) {
  act(() => root.render(node));
}

function key(target: HTMLElement, value: string) {
  const event = new KeyboardEvent("keydown", { key: value, bubbles: true, cancelable: true });
  act(() => target.dispatchEvent(event));
  return event;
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

describe("ListRow", () => {
  it("renders non-interactive div/li rows with leading, title, description, meta, actions, size, and divider", () => {
    render(
      <ul>
        <ListRow
          as="li"
          size="lg"
          selected
          divider={false}
          leading={<span>Icon</span>}
          title="Sodium"
          description="Modern rendering engine"
          meta="0.6.5"
          actions={<button type="button">Remove</button>}
        />
      </ul>,
    );

    const row = container.querySelector<HTMLLIElement>("li.vx-list-row")!;
    expect(row.dataset.size).toBe("lg");
    expect(row.hasAttribute("data-selected")).toBe(true);
    expect(row.hasAttribute("data-divider")).toBe(false);
    expect(row.querySelector(".vx-list-row__button")).toBeNull();
    expect(row.querySelector(".vx-list-row__leading")?.textContent).toBe("Icon");
    expect(row.querySelector(".vx-list-row__title")?.textContent).toBe("Sodium");
    expect(row.querySelector(".vx-list-row__description")?.textContent).toBe("Modern rendering engine");
    expect(row.querySelector(".vx-list-row__meta")?.textContent).toBe("0.6.5");
    expect(row.querySelector(".vx-list-row__actions button")?.textContent).toBe("Remove");
  });

  it("renders an interactive inset-focus button with sibling actions and zero nested buttons", () => {
    const onRowClick = vi.fn();
    const onActionClick = vi.fn();

    render(
      <ListRow
        leading={<span>Icon</span>}
        title="Iris Shaders"
        description="Shader pack loader"
        meta="1.8.1"
        selected
        onClick={onRowClick}
        actions={<button type="button" onClick={onActionClick}>Configure</button>}
      />,
    );

    const row = container.querySelector<HTMLElement>(".vx-list-row")!;
    expect(row.dataset.divider).toBe("true");
    expect(row.dataset.interactive).toBe("true");

    const rowButton = row.querySelector<HTMLButtonElement>("button.vx-list-row__button")!;
    expect(rowButton.type).toBe("button");
    expect(rowButton.classList.contains("vx-row-interactive")).toBe(true);
    expect(rowButton.dataset.focusMode).toBe("inset");
    expect(rowButton.hasAttribute("data-selected")).toBe(true);
    expect(rowButton.querySelectorAll("button")).toHaveLength(0);

    const actionButton = row.querySelector<HTMLButtonElement>(".vx-list-row__actions button")!;
    act(() => actionButton.click());
    expect(onActionClick).toHaveBeenCalledTimes(1);
    expect(onRowClick).not.toHaveBeenCalled();

    act(() => rowButton.click());
    expect(onRowClick).toHaveBeenCalledTimes(1);
  });

  it("triggers onClick on Space/Enter without submitting an enclosing form and respects disabled", () => {
    const onRowClick = vi.fn();
    const onDisabledClick = vi.fn();
    const onSubmit = vi.fn((event: React.FormEvent) => event.preventDefault());

    render(
      <form onSubmit={onSubmit}>
        <ListRow title="Active row" onClick={onRowClick} />
        <ListRow title="Disabled row" disabled onClick={onDisabledClick} />
      </form>,
    );

    const [activeBtn, disabledBtn] = Array.from(
      container.querySelectorAll<HTMLButtonElement>("button.vx-list-row__button"),
    );

    expect(key(activeBtn, "Enter").defaultPrevented).toBe(true);
    expect(key(activeBtn, " ").defaultPrevented).toBe(true);
    expect(onRowClick).toHaveBeenCalledTimes(2);
    expect(onSubmit).not.toHaveBeenCalled();

    expect(disabledBtn.disabled).toBe(true);
    key(disabledBtn, "Enter");
    key(disabledBtn, " ");
    act(() => disabledBtn.click());
    expect(onDisabledClick).not.toHaveBeenCalled();
  });
});
