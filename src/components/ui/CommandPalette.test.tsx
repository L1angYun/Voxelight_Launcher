// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act, createElement, useState, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n, type LauncherI18n } from "../../i18n";
import { CommandPalette, filterPaletteItems, type CommandPaletteItem } from "./CommandPalette";

vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => ({ effects: "full", reducedMotion: false }) }));

let container: HTMLDivElement;
let root: Root;
let i18n: LauncherI18n;
let originalScrollIntoView: typeof HTMLElement.prototype.scrollIntoView | undefined;

const defaultItems: CommandPaletteItem[] = [
  { id: "home", label: "Go to Home", group: "Navigation", shortcut: ["Ctrl", "1"], onRun: vi.fn() },
  { id: "library", label: "Go to Library", group: "Navigation", shortcut: ["Ctrl", "2"], onRun: vi.fn() },
  { id: "instance", label: "Synthetic instance", group: "Instances", onRun: vi.fn() },
  { id: "settings", label: "Appearance settings", group: "Settings", onRun: vi.fn() },
  { id: "help", label: "Show keyboard shortcuts", group: "Actions", shortcut: ["?"], onRun: vi.fn() },
];

const defaultProps: ComponentProps<typeof CommandPalette> = {
  open: true,
  onOpenChange: vi.fn(),
  title: "Command palette",
  description: "Search views and instances",
  placeholder: "Type a command...",
  emptyLabel: "No matching command",
  closeLabel: "Close",
  items: defaultItems,
};

async function renderPalette(overrides: Partial<ComponentProps<typeof CommandPalette>> = {}) {
  await act(async () => {
    root.render(
      createElement(
        I18nextProvider,
        { i18n },
        createElement(CommandPalette, { ...defaultProps, ...overrides }),
      ),
    );
  });
}

async function type(input: HTMLInputElement, value: string) {
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    setValue.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function options() {
  return [...document.querySelectorAll<HTMLElement>('.vx-command-palette__item[role="option"]')];
}

function selectedOptions() {
  return options().filter((option) => option.getAttribute("aria-selected") === "true");
}

beforeEach(async () => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  HTMLDialogElement.prototype.showModal ??= function showModal() {
    this.open = true;
  };
  HTMLDialogElement.prototype.close ??= function close() {
    this.open = false;
  };
  originalScrollIntoView = HTMLElement.prototype.scrollIntoView;
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  document.querySelectorAll("dialog").forEach((dialog) => dialog.remove());
  if (originalScrollIntoView) {
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      writable: true,
      value: originalScrollIntoView,
    });
  } else {
    Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
  }
  vi.restoreAllMocks();
});

describe("CommandPalette", () => {
  it("ranks direct label matches ahead of group or keyword matches", () => {
    const items: CommandPaletteItem[] = [
      { id: "lib", label: "Go to Library", group: "Navigation", keywords: "mods", onRun: vi.fn() },
      { id: "set", label: "Settings", group: "Navigation", keywords: "java", onRun: vi.fn() },
    ];
    expect(filterPaletteItems(items, "set").map((item) => item.id)).toEqual(["set"]);
    expect(filterPaletteItems(items, "mod").map((item) => item.id)).toEqual(["lib"]);
    expect(filterPaletteItems(items, "zzz")).toEqual([]);
  });

  it("keeps a row that still matches while the query grows, so the list never plays in again for every letter", async () => {
    await renderPalette();
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;
    await type(input, "go");
    const library = options().find((option) => option.textContent?.includes("Library"))!;
    await type(input, "go to l");
    expect(options().find((option) => option.textContent?.includes("Library"))).toBe(library);
  });

  it("draws the highlight as one mark that moves to the selected row", async () => {
    await renderPalette();
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;
    expect(document.querySelectorAll("[data-selection-mark]")).toHaveLength(1);
    expect(selectedOptions()[0].querySelector("[data-selection-mark]")).not.toBeNull();
    await act(async () => { input.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true })); });
    expect(document.querySelectorAll("[data-selection-mark]")).toHaveLength(1);
    expect(options().indexOf(selectedOptions()[0])).toBe(1);
    expect(selectedOptions()[0].querySelector("[data-selection-mark]")).not.toBeNull();
  });

  it("presses the pictured arrow key while the real one is held", async () => {
    await renderPalette();
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;
    const pressed = () => [...document.querySelectorAll(".vx-kbd[data-pressed]")].map((key) => key.textContent);
    const send = (type: string, key: string) => act(async () => {
      input.dispatchEvent(new KeyboardEvent(type, { key, bubbles: true }));
    });
    expect(pressed()).toEqual([]);
    await send("keydown", "ArrowDown");
    expect(pressed()).toEqual(["↓"]);
    await send("keyup", "ArrowDown");
    expect(pressed()).toEqual([]);
    await send("keydown", "ArrowUp");
    expect(pressed()).toEqual(["↑"]);
    await act(async () => input.dispatchEvent(new FocusEvent("focusout", { bubbles: true })));
    expect(pressed()).toEqual([]);
  });

  it("draws no ribbed band across the top of the sheet", async () => {
    await renderPalette({ items: [] });
    const dialog = document.querySelector("dialog.vx-command-palette");
    expect(dialog?.querySelector(".vx-fluted-band, .vx-fluted-accent")).toBeNull();
    expect(document.querySelector(".vx-command-palette__body .vx-command-palette__input")).not.toBeNull();
  });

  it("browses by group with sticky headings and 36px single-line rows", async () => {
    await renderPalette();
    const groups = [...document.querySelectorAll<HTMLElement>('.vx-command-palette__list > li[role="group"]')];
    expect(groups).toHaveLength(4);
    expect(groups.map((group) => group.getAttribute("aria-labelledby"))).toEqual(
      groups.map((group) => group.querySelector(".vx-command-palette__group")?.id),
    );
    expect([...document.querySelectorAll(".vx-command-palette__group")].map((heading) => heading.textContent))
      .toEqual(["Navigation", "Instances", "Settings", "Actions"]);
    expect(options()).toHaveLength(5);
    expect(options().every((option) => option.querySelector(".vx-command-palette__meta") === null)).toBe(true);
    expect(selectedOptions()).toHaveLength(1);
    expect(document.querySelectorAll("kbd.vx-kbd").length).toBeGreaterThanOrEqual(3);
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;
    expect(input.getAttribute("role")).toBe("combobox");
    expect(input.getAttribute("aria-expanded")).toBe("true");
    expect(input.getAttribute("aria-activedescendant")).toBe(options()[0].id);
  });

  it("ranks one flat filtered list and shows the group as a trailing label", async () => {
    await renderPalette();
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;
    await type(input, "library");
    expect(document.querySelectorAll('[role="group"]')).toHaveLength(0);
    expect(options().map((option) => option.querySelector(".vx-command-palette__label")?.textContent))
      .toEqual(["Go to Library"]);
    expect(options()[0].querySelector(".vx-command-palette__meta")?.textContent).toBe("Navigation");
    expect(selectedOptions()).toHaveLength(1);
    expect(input.getAttribute("aria-expanded")).toBe("true");
    expect(input.getAttribute("aria-activedescendant")).toBe(options()[0].id);
  });

  it("supports ArrowDown navigation and Enter execution across groups", async () => {
    const onOpenChange = vi.fn();
    const runFirst = vi.fn();
    const runSecond = vi.fn();
    const runThird = vi.fn();
    const items: CommandPaletteItem[] = [
      { id: "home", label: "Go to Home", group: "Navigation", shortcut: ["Ctrl", "1"], onRun: runFirst },
      { id: "library", label: "Go to Library", group: "Navigation", shortcut: ["Ctrl", "2"], onRun: runSecond },
      { id: "help", label: "Show keyboard shortcuts", group: "Actions", shortcut: ["?"], onRun: runThird },
    ];
    await renderPalette({ onOpenChange, items });

    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;
    const list = options();
    expect(list).toHaveLength(3);
    expect(list[0].getAttribute("aria-selected")).toBe("true");

    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    });
    expect(options()[1].getAttribute("aria-selected")).toBe("true");

    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true }));
    });
    expect(options()[2].getAttribute("aria-selected")).toBe("true");

    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(runFirst).not.toHaveBeenCalled();
    expect(runSecond).not.toHaveBeenCalled();
    expect(runThird).toHaveBeenCalledTimes(1);
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("scrolls only keyboard moves and search resets, never pointer hover", async () => {
    const scrollIntoView = vi.fn();
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      writable: true,
      value: scrollIntoView,
    });
    await renderPalette();
    scrollIntoView.mockClear();
    const list = options();
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;

    // Hovering an option changes only the highlight.
    await act(async () => {
      list[2].dispatchEvent(new MouseEvent("mouseover", { bubbles: true, relatedTarget: document.body }));
    });
    expect(list[2].getAttribute("aria-selected")).toBe("true");
    expect(selectedOptions()).toHaveLength(1);
    expect(scrollIntoView).not.toHaveBeenCalled();

    // Keyboard navigation keeps the active option visible.
    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }));
    });
    expect(scrollIntoView).toHaveBeenCalledTimes(1);
    expect(scrollIntoView).toHaveBeenLastCalledWith({ block: "nearest" });

    // A search reset scrolls the new first result too.
    scrollIntoView.mockClear();
    await type(input, "Library");
    expect(scrollIntoView).toHaveBeenCalledTimes(1);
    expect(scrollIntoView).toHaveBeenLastCalledWith({ block: "nearest" });
  });

  it("shows SearchX and the queried no-results copy", async () => {
    await renderPalette();
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;
    await type(input, "zzzzz");
    const empty = document.querySelector<HTMLElement>(".vx-command-palette__empty")!;
    expect(empty.getAttribute("role")).toBe("status");
    expect(empty.querySelector("svg")).not.toBeNull();
    expect(empty.textContent).toContain("No results for “zzzzz”");
    expect(input.getAttribute("aria-expanded")).toBe("false");
    expect(input.getAttribute("aria-controls")).toBeNull();
    expect(input.getAttribute("aria-activedescendant")).toBeNull();
  });

  it("puts Ask Lumen first only for a free-text query when it is available", async () => {
    const onAskLumen = vi.fn();
    const onOpenChange = vi.fn();
    await renderPalette({ onAskLumen, onOpenChange });
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;
    expect(document.querySelector(".vx-command-palette__item--ask")).toBeNull();

    await type(input, "  why did my game crash  ");
    const ask = document.querySelector<HTMLElement>(".vx-command-palette__item--ask")!;
    expect(ask).not.toBeNull();
    expect(options()[0]).toBe(ask);
    expect(ask.textContent).toContain("Ask Lumen: “why did my game crash”");
    expect(ask.getAttribute("aria-selected")).toBe("true");

    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(onAskLumen).toHaveBeenCalledWith("why did my game crash");
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("leaves Enter and the arrows to an input method that is still composing", async () => {
    const onAskLumen = vi.fn();
    await renderPalette({ onAskLumen });
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;
    await type(input, "weishenme");
    const press = (init: KeyboardEventInit) => act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }));
    });
    await press({ key: "Enter", isComposing: true });
    await press({ key: "Enter", keyCode: 229 });
    expect(onAskLumen).not.toHaveBeenCalled();
    await press({ key: "Enter" });
    expect(onAskLumen).toHaveBeenCalledWith("weishenme");
  });

  it("does not offer Ask Lumen when Lumen is not configured", async () => {
    await renderPalette();
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;
    await type(input, "why did my game crash");
    expect(document.querySelector(".vx-command-palette__item--ask")).toBeNull();
    expect(document.querySelector(".vx-command-palette__footer")?.textContent).not.toContain("Lumen");
  });

  it("returns focus to the opener when Escape closes the layer", async () => {
    function Harness() {
      const [open, setOpen] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setOpen(true)}>Open palette</button>
          <CommandPalette {...defaultProps} open={open} onOpenChange={setOpen} items={[]} />
        </>
      );
    }
    await act(async () => {
      root.render(createElement(I18nextProvider, { i18n }, createElement(Harness)));
    });
    const opener = document.querySelector<HTMLButtonElement>("button")!;
    await act(async () => opener.focus());
    await act(async () => opener.click());
    const dialog = document.querySelector<HTMLDialogElement>("dialog.vx-command-palette")!;
    expect(dialog.open).toBe(true);

    await act(async () => {
      dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    await act(async () => {
      dialog.dispatchEvent(new Event("close", { bubbles: true }));
    });
    expect(dialog.open).toBe(false);
    expect(document.activeElement).toBe(opener);
  });
});

describe("Command palette placement", () => {
  it("uses a fixed top anchor and a 36px row with sticky browse headings", () => {
    const css = readFileSync("src/components/ui/command-palette.css", "utf8").replace(/\s+/g, " ");
    expect(css).toContain(
      "margin: calc(var(--shell-height) + var(--space-5)) auto auto;",
    );
    expect(css).toContain("--palette-max-block: 460px;");
    expect(css).toContain("block-size: var(--row-sm);");
    expect(css).toContain("position: sticky;");
    expect(css).toContain("scroll-padding-block-start: var(--space-6);");
  });
});
