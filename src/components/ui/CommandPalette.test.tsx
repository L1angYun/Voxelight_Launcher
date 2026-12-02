// @vitest-environment jsdom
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
});
