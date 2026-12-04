// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Rail, RailList, RailListItem, Workspace } from "./Workspace";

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

describe("Workspace, Rail, RailList, and RailListItem", () => {
  it("renders Workspace and Rail with optional header, tag, and aria-label", () => {
    render(
      <Workspace className="custom-workspace">
        <Rail as="nav" label="Instances" header={<span>Header</span>}>
          <div>Rail body</div>
        </Rail>
        <main>Main content</main>
      </Workspace>,
    );

    const workspace = container.querySelector<HTMLElement>(".vx-workspace");
    expect(workspace).not.toBeNull();
    expect(workspace?.classList.contains("custom-workspace")).toBe(true);

    const rail = container.querySelector<HTMLElement>("nav.vx-rail");
    expect(rail).not.toBeNull();
    expect(rail?.getAttribute("aria-label")).toBe("Instances");
    expect(rail?.firstElementChild?.classList.contains("vx-rail__header")).toBe(true);
    expect(rail?.firstElementChild?.textContent).toBe("Header");
  });

  it("renders RailListItem options with icon, title, meta, selected state, and zero nested buttons", () => {
    const onSelect = vi.fn();
    const onAction = vi.fn();

    render(
      <Rail>
        <RailList label="Profiles">
          <RailListItem
            icon={<svg data-testid="item-icon" />}
            title="Fabric 1.21.4"
            meta="24 mods"
            selected
            onSelect={onSelect}
            actions={<button type="button" onClick={onAction}>Options</button>}
          />
          <RailListItem
            title="Disabled profile"
            disabled
            onSelect={onSelect}
          />
        </RailList>
      </Rail>,
    );

    const listbox = container.querySelector<HTMLElement>('[role="listbox"]');
    expect(listbox?.getAttribute("aria-label")).toBe("Profiles");

    const items = container.querySelectorAll<HTMLElement>(".vx-rail-list__item");
    expect(items).toHaveLength(2);
    expect(items[0].hasAttribute("data-selected")).toBe(true);
    expect(items[1].hasAttribute("data-disabled")).toBe(true);

    const options = container.querySelectorAll<HTMLButtonElement>("button.vx-rail-list__button");
    expect(options).toHaveLength(2);
    expect(options[0].getAttribute("role")).toBe("option");
    expect(options[0].getAttribute("aria-selected")).toBe("true");
    expect(options[0].dataset.focusMode).toBe("inset");
    expect(options[0].classList.contains("vx-row-interactive")).toBe(true);
    expect(options[0].querySelectorAll("button")).toHaveLength(0);

    const iconWrap = options[0].querySelector(".vx-rail-list__icon");
    expect(iconWrap?.getAttribute("aria-hidden")).toBe("true");
    expect(options[0].querySelector(".vx-rail-list__title")?.textContent).toBe("Fabric 1.21.4");
    expect(options[0].querySelector(".vx-rail-list__meta")?.textContent).toBe("24 mods");

    const actionButton = items[0].querySelector<HTMLButtonElement>(".vx-rail-list__actions button")!;
    act(() => actionButton.click());
    expect(onAction).toHaveBeenCalledTimes(1);
    expect(onSelect).not.toHaveBeenCalled();

    act(() => options[0].click());
    expect(onSelect).toHaveBeenCalledTimes(1);

    act(() => options[1].click());
    expect(onSelect).toHaveBeenCalledTimes(1);
  });

  it("supports ArrowUp, ArrowDown, Home, and End roving focus among enabled items", () => {
    render(
      <RailList label="Instances">
        <RailListItem
          title="First"
          actions={<button type="button">Edit</button>}
        />
        <RailListItem title="Second (disabled)" disabled />
        <RailListItem title="Third" selected />
        <RailListItem title="Fourth" />
      </RailList>,
    );

    const options = Array.from(container.querySelectorAll<HTMLButtonElement>("button.vx-rail-list__button"));
    const [first, , third, fourth] = options;

    // Initial roving tabIndex lands on the selected enabled option.
    expect(first.tabIndex).toBe(-1);
    expect(third.tabIndex).toBe(0);
    expect(fourth.tabIndex).toBe(-1);

    third.focus();
    expect(key(third, "ArrowDown").defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(fourth);
    expect(fourth.tabIndex).toBe(0);
    expect(third.tabIndex).toBe(-1);

    // Wraps from last enabled back to first enabled.
    key(fourth, "ArrowDown");
    expect(document.activeElement).toBe(first);

    // Wraps backward from first to last enabled.
    key(first, "ArrowUp");
    expect(document.activeElement).toBe(fourth);

    // Skips disabled item when moving up from third.
    key(fourth, "ArrowUp");
    expect(document.activeElement).toBe(third);
    key(third, "ArrowUp");
    expect(document.activeElement).toBe(first);

    // Home and End jump to first and last enabled items.
    key(first, "End");
    expect(document.activeElement).toBe(fourth);
    key(fourth, "Home");
    expect(document.activeElement).toBe(first);

    // Arrow keys inside sibling actions do not hijack focus.
    const actionButton = container.querySelector<HTMLButtonElement>(".vx-rail-list__actions button")!;
    actionButton.focus();
    expect(key(actionButton, "ArrowDown").defaultPrevented).toBe(false);
    expect(document.activeElement).toBe(actionButton);
  });
});
