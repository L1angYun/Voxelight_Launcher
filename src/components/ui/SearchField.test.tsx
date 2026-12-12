// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import {
  focusRegisteredSearchTarget,
  registerSearchTarget,
  SearchField,
} from "./SearchField";

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

async function renderWithI18n(node: React.ReactNode) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => {
    root.render(<I18nextProvider i18n={i18n}>{node}</I18nextProvider>);
  });
}

describe("SearchField", () => {
  it("shows the clear button only when non-empty and refocuses the input on clear", async () => {
    const onChange = vi.fn();
    function Harness() {
      const [query, setQuery] = useState("sodium");
      return (
        <SearchField
          label="Search mods"
          value={query}
          onChange={(next) => {
            onChange(next);
            setQuery(next);
          }}
        />
      );
    }

    await renderWithI18n(<Harness />);
    const input = container.querySelector<HTMLInputElement>("input[type='search']")!;
    expect(input.getAttribute("aria-label")).toBe("Search mods");
    const clearButton = container.querySelector<HTMLButtonElement>(".vx-search-field__clear")!;
    expect(clearButton).not.toBeNull();
    expect(clearButton.type).toBe("button");
    expect(clearButton.getAttribute("aria-label")).toBe("Clear");

    await act(async () => {
      clearButton.click();
    });
    expect(onChange).toHaveBeenCalledWith("");
    expect(input.value).toBe("");
    expect(document.activeElement).toBe(input);
    expect(container.querySelector(".vx-search-field__clear")).toBeNull();
  });

  it("hides the clear button when disabled and supports custom clearLabel and lg size", async () => {
    await renderWithI18n(
      <>
        <SearchField
          label="Primary search"
          size="lg"
          value="fabric"
          clearLabel="Reset query"
          onChange={() => {}}
          trailing={<span data-testid="trailing">12</span>}
        />
        <SearchField
          label="Disabled search"
          value="locked"
          disabled
          onChange={() => {}}
        />
      </>,
    );

    const fields = container.querySelectorAll<HTMLElement>(".vx-search-field");
    expect(fields[0].classList.contains("vx-search-field--lg")).toBe(true);
    expect(fields[0].dataset.size).toBe("lg");
    expect(fields[0].querySelector(".vx-search-field__clear")?.getAttribute("aria-label")).toBe("Reset query");
    expect(fields[0].querySelector('[data-testid="trailing"]')?.textContent).toBe("12");
    expect(fields[1].querySelector(".vx-search-field__clear")).toBeNull();
  });

  it("invokes onSubmit on Enter and calls onKeyDown", async () => {
    const onSubmit = vi.fn();
    const onKeyDown = vi.fn();
    await renderWithI18n(
      <SearchField
        label="Search"
        value="iris"
        onChange={() => {}}
        onKeyDown={onKeyDown}
        onSubmit={onSubmit}
      />,
    );

    const input = container.querySelector<HTMLInputElement>("input")!;
    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(onKeyDown).toHaveBeenCalledTimes(1);
    expect(onSubmit).toHaveBeenCalledWith("iris");
  });

  it("does not submit while an input method is still composing", async () => {
    const onSubmit = vi.fn();
    await renderWithI18n(<SearchField label="Search" value="guang" onChange={() => {}} onSubmit={onSubmit} />);
    const input = container.querySelector<HTMLInputElement>("input")!;
    const press = (init: KeyboardEventInit) => act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, ...init }));
    });
    await press({ isComposing: true });
    expect(onSubmit).not.toHaveBeenCalled();
    await press({});
    expect(onSubmit).toHaveBeenCalledWith("guang");
  });

  it("registers mounted search inputs and focuses the highest-priority visible enabled target", async () => {
    await renderWithI18n(
      <>
        <SearchField
          label="Page search"
          value=""
          shortcutPriority={1}
          onChange={() => {}}
        />
        <SearchField
          label="Overlay search"
          value=""
          shortcutPriority={5}
          onChange={() => {}}
        />
        <SearchField
          label="Opted out search"
          value=""
          shortcutPriority={20}
          registerCtrlF={false}
          onChange={() => {}}
        />
      </>,
    );

    const inputs = container.querySelectorAll<HTMLInputElement>("input");
    expect(focusRegisteredSearchTarget()).toBe(true);
    expect(document.activeElement).toBe(inputs[1]);

    // Hidden high-priority target is skipped in favor of visible enabled target.
    const hiddenInput = document.createElement("input");
    hiddenInput.style.display = "none";
    container.append(hiddenInput);
    const unregisterHidden = registerSearchTarget(hiddenInput, 50);

    // Disabled high-priority target is also skipped.
    const disabledInput = document.createElement("input");
    disabledInput.disabled = true;
    container.append(disabledInput);
    const unregisterDisabled = registerSearchTarget(disabledInput, 40);

    inputs[0].focus();
    expect(focusRegisteredSearchTarget()).toBe(true);
    expect(document.activeElement).toBe(inputs[1]);

    unregisterHidden();
    unregisterDisabled();
  });

  it("unregisters automatically on unmount and returns false when no target is available", async () => {
    await renderWithI18n(
      <SearchField label="Solo search" value="" onChange={() => {}} />,
    );
    expect(focusRegisteredSearchTarget()).toBe(true);

    await act(async () => {
      root.render(<div />);
    });
    expect(focusRegisteredSearchTarget()).toBe(false);
  });
});
