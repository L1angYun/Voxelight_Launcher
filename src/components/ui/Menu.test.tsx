// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { MenuButton, MenuItem } from "./Menu";

vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: React.ReactNode; className: string }) =>
    <div className={className}>{children}</div>,
}));

it("skips a disabled Aurora menu, uses roving focus, opens at either end, and restores focus on Escape or selection", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  const provider = document.createElement("div");
  provider.className = "vx-glass-provider";
  provider.append(host);
  const dialog = document.createElement("dialog");
  dialog.open = true;
  dialog.append(provider);
  document.body.append(dialog);
  const root = createRoot(host);
  const choose = vi.fn(() => document.activeElement);
  try {
    await act(async () => root.render(
      <MenuButton label="More">
        <MenuItem onSelect={choose}>First</MenuItem>
        <MenuItem onSelect={choose} disabled>Unavailable</MenuItem>
        <MenuItem onSelect={choose} tone="danger">Last</MenuItem>
      </MenuButton>,
    ));
    const trigger = host.querySelector("button")!;
    vi.spyOn(trigger, "getBoundingClientRect").mockReturnValue(new DOMRect(200, 100, 32, 32));
    trigger.focus();
    const press = async (key: string) => {
      const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
      await act(async () => { document.activeElement!.dispatchEvent(event); });
      return event;
    };
    await act(async () => root.render(
      <MenuButton label="More"><MenuItem onSelect={choose} disabled>Aurora</MenuItem></MenuButton>,
    ));
    await press("ArrowUp");
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    await act(async () => root.render(
      <MenuButton label="More">
        <MenuItem onSelect={choose}>First</MenuItem>
        <MenuItem onSelect={choose} disabled>Unavailable</MenuItem>
        <MenuItem onSelect={choose} tone="danger">Last</MenuItem>
      </MenuButton>,
    ));
    await press("ArrowUp");
    const popup = dialog.querySelector("[popover=manual]")!;
    expect(popup.parentElement).toBe(dialog);
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    const [first, disabled, last] = popup.querySelectorAll<HTMLButtonElement>("[role=menuitem]");
    expect(last.dataset.tone).toBe("danger");
    expect(document.activeElement).toBe(last);
    await press("ArrowUp");
    expect(document.activeElement).toBe(first);
    expect([first, disabled, last].map(item => item.tabIndex)).toEqual([0, -1, -1]);
    expect((await press("Escape")).defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(trigger);
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(dialog.open).toBe(true);
    await press("ArrowDown");
    await act(async () => { (document.activeElement as HTMLButtonElement).click(); });
    expect(choose).toHaveBeenCalledTimes(1);
    expect(choose.mock.results[0].value).toBe(trigger);
  } finally {
    await act(async () => root.unmount());
    dialog.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  }
});
