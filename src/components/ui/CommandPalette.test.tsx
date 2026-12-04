// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CommandPalette, filterPaletteItems, type CommandPaletteItem } from "./CommandPalette";

let container: HTMLDivElement;
let root: Root;

describe("CommandPalette", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    HTMLDialogElement.prototype.showModal ??= function showModal() {
      this.open = true;
    };
    HTMLDialogElement.prototype.close ??= function close() {
      this.open = false;
    };
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    document.querySelectorAll("dialog").forEach((dialog) => dialog.remove());
  });

  it("ranks direct label matches ahead of group or keyword matches", () => {
    const items: CommandPaletteItem[] = [
      { id: "lib", label: "Go to Library", group: "Navigation", keywords: "mods", onRun: vi.fn() },
      { id: "set", label: "Settings", group: "Navigation", keywords: "java", onRun: vi.fn() },
    ];
    expect(filterPaletteItems(items, "set").map((item) => item.id)).toEqual(["set"]);
    expect(filterPaletteItems(items, "mod").map((item) => item.id)).toEqual(["lib"]);
    expect(filterPaletteItems(items, "zzz")).toEqual([]);
  });

  it("renders the integrated fluted band inside the dialog and outside the palette body", async () => {
    await act(async () => {
      root.render(
        createElement(CommandPalette, {
          open: true,
          onOpenChange: vi.fn(),
          title: "Command palette",
          description: "Search views and instances",
          placeholder: "Type a command...",
          emptyLabel: "No matching command",
          closeLabel: "Close",
          items: [],
        }),
      );
    });
    expect(document.querySelector(".vx-fluted-accent")).toBeNull();
    const dialog = document.querySelector("dialog.vx-command-palette");
    const body = document.querySelector(".vx-command-palette__body");
    const band = dialog?.querySelector(".vx-fluted-band");
    expect(band).not.toBeNull();
    expect(band?.getAttribute("aria-hidden")).toBe("true");
    expect(body?.querySelector(".vx-fluted-band")).toBeNull();
    expect(document.querySelector(".vx-command-palette__body .vx-command-palette__input")).not.toBeNull();
  });

  it("supports keyboard ArrowDown navigation and Enter execution", async () => {
    const onOpenChange = vi.fn();
    const runFirst = vi.fn();
    const runSecond = vi.fn();
    const items: CommandPaletteItem[] = [
      { id: "home", label: "Go to Play", group: "Navigation", shortcut: ["Ctrl", "1"], onRun: runFirst },
      { id: "library", label: "Go to Library", group: "Navigation", shortcut: ["Ctrl", "2"], onRun: runSecond },
    ];

    await act(async () => {
      root.render(
        createElement(CommandPalette, {
          open: true,
          onOpenChange,
          title: "Command palette",
          description: "Search views and instances",
          placeholder: "Type a command...",
          emptyLabel: "No matching command",
          closeLabel: "Close",
          items,
        }),
      );
    });

    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;
    expect(input.getAttribute("role")).toBe("combobox");
    const options = [...document.querySelectorAll<HTMLElement>('.vx-command-palette__item[role="option"]')];
    expect(options).toHaveLength(2);
    expect(options[0].getAttribute("aria-selected")).toBe("true");

    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    });
    expect(options[1].getAttribute("aria-selected")).toBe("true");

    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(runFirst).not.toHaveBeenCalled();
    expect(runSecond).toHaveBeenCalledTimes(1);
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("scrolls only keyboard moves and search resets, never pointer hover", async () => {
    const scrollIntoView = vi.fn();
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      writable: true,
      value: scrollIntoView,
    });
    const items: CommandPaletteItem[] = [
      { id: "home", label: "Go to Play", group: "Navigation", onRun: vi.fn() },
      { id: "library", label: "Go to Library", group: "Navigation", onRun: vi.fn() },
      { id: "settings", label: "Go to Settings", group: "Navigation", onRun: vi.fn() },
    ];
    await act(async () => {
      root.render(
        createElement(CommandPalette, {
          open: true,
          onOpenChange: vi.fn(),
          title: "Command palette",
          description: "Search views and instances",
          placeholder: "Type a command...",
          emptyLabel: "No matching command",
          closeLabel: "Close",
          items,
        }),
      );
    });
    scrollIntoView.mockClear();
    const options = [...document.querySelectorAll<HTMLElement>('.vx-command-palette__item[role="option"]')];
    const input = document.querySelector<HTMLInputElement>(".vx-command-palette__input")!;

    // Hovering an option at the list edge changes only the highlight.
    await act(async () => {
      options[2].dispatchEvent(new MouseEvent("mouseover", { bubbles: true, relatedTarget: document.body }));
    });
    expect(options[2].getAttribute("aria-selected")).toBe("true");
    expect(scrollIntoView).not.toHaveBeenCalled();

    // Keyboard navigation keeps the active option visible.
    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }));
    });
    expect(scrollIntoView).toHaveBeenCalledTimes(1);
    expect(scrollIntoView).toHaveBeenLastCalledWith({ block: "nearest" });

    // A search reset scrolls the new first result too.
    scrollIntoView.mockClear();
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    await act(async () => {
      setValue.call(input, "Settings");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(scrollIntoView).toHaveBeenCalledTimes(1);
    expect(scrollIntoView).toHaveBeenLastCalledWith({ block: "nearest" });
    Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
  });
});

describe("Command palette placement", () => {
  it("anchors the dialog below the floating nav so filtering never moves its input", () => {
    const css = readFileSync("src/components/ui/command-palette.css", "utf8").replace(/\s+/g, " ");
    expect(css).toContain(
      "margin: max(calc(var(--shell-height) + var(--space-5)), 12vh) auto auto;",
    );
  });
});
