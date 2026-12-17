// @vitest-environment jsdom
import { act, useRef, useState, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { AccountPopover, type AccountPopoverProps } from "./AccountPopover";

vi.mock("../AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
  useOptionalAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: ReactNode; className?: string }) =>
    <div className={className}>{children}</div>,
}));
vi.mock("../../features/accounts/LoginDialog", () => ({
  LoginDialog: ({ open }: { open: boolean }) => open ? <div data-testid="login-dialog" /> : null,
}));
const commandMock = vi.hoisted(() => vi.fn());
vi.mock("../../lib/launcher", async importOriginal => {
  const actual = await importOriginal<typeof import("../../lib/launcher")>();
  return { ...actual, command: commandMock };
});
const launcherState = vi.hoisted(() => ({ current: null as Record<string, unknown> | null }));
vi.mock("../controller/LauncherProvider", () => ({ useLauncher: () => launcherState.current }));

const currentAccount = {
  id: "current", username: "Steve", uuid: "00000000-0000-0000-0000-000000000001",
  type: "microsoft", isSelected: true, expiresAt: null,
};
const otherAccount = {
  id: "other", username: "Alex", uuid: "00000000-0000-0000-0000-000000000002",
  type: "offline", isSelected: false,
};
let anchor = { x: 100, y: 24, width: 44, height: 44 };
let root: Root;
let container: HTMLDivElement;
let reloadMock = vi.fn();
let manageMock = vi.fn();

function Harness({ placement, align, renewalNeeded }: Pick<AccountPopoverProps, "placement" | "align" | "renewalNeeded">) {
  const anchorRef = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  return <>
    <button ref={anchorRef} type="button" data-testid="opener" aria-expanded={open}
      onClick={() => setOpen(true)}>Open accounts</button>
    <AccountPopover anchorRef={anchorRef} open={open} onOpenChange={setOpen} placement={placement} align={align}
      id="account-menu" onManage={manageMock} renewalNeeded={renewalNeeded} />
  </>;
}

async function render(ui: ReactNode) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>{ui}</I18nextProvider>));
}

function opener() {
  return container.querySelector<HTMLButtonElement>('[data-testid="opener"]')!;
}

async function click(element: Element | null | undefined) {
  expect(element).toBeTruthy();
  await act(async () => { (element as HTMLElement).click(); });
}

function button(label: string) {
  return [...document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button')]
    .find(element => element.textContent?.includes(label));
}

function popup() {
  return document.querySelector<HTMLElement>(".vx-account-popup");
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  anchor = { x: 100, y: 24, width: 44, height: 44 };
  Object.defineProperty(window, "innerWidth", { configurable: true, value: 1440 });
  Object.defineProperty(window, "innerHeight", { configurable: true, value: 930 });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    if (this.dataset.testid === "opener") return new DOMRect(anchor.x, anchor.y, anchor.width, anchor.height);
    return new DOMRect();
  });
  reloadMock = vi.fn().mockResolvedValue(undefined);
  manageMock = vi.fn();
  commandMock.mockReset();
  commandMock.mockResolvedValue(undefined);
  launcherState.current = {
    activeAccount: currentAccount,
    accountAppearance: { skinUrl: null },
    data: {
      accounts: [currentAccount, otherAccount],
      instances: [],
      capabilities: { microsoftBuiltinClientId: true },
    },
    config: {},
    reload: reloadMock,
  };
  container = document.createElement("div");
  container.className = "vx-glass-provider";
  container.dataset.glassMode = "lite";
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  document.querySelectorAll(".vx-anchored-popup").forEach(element => element.remove());
  container.remove();
  vi.restoreAllMocks();
});

describe("AccountPopover", () => {
  it("opens below a bar chip as a 320px account layer with the current and other accounts", async () => {
    await render(<Harness />);
    await click(opener());

    const panel = popup()!;
    expect(panel).not.toBeNull();
    expect(panel.dataset.placement).toBe("bottom");
    expect(panel.style.width).toBe("320px");
    expect(Number.parseFloat(panel.style.top)).toBe(anchor.y + anchor.height + 8);

    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(dialog.getAttribute("aria-label")).toBe("Accounts");
    expect(dialog.textContent).toContain("Steve");
    expect(dialog.textContent).toContain("Alex");
    expect(dialog.textContent).toContain("Microsoft");
    expect(dialog.textContent).toContain("Offline");
    expect(dialog.textContent).toContain("Add account");
    expect(dialog.textContent).toContain("Manage accounts and skins");
    expect(dialog.querySelector(".vx-account-popup__choices")?.getAttribute("aria-label")).toBe("Other accounts");
    expect(opener().getAttribute("aria-expanded")).toBe("true");
    // The first control is the first other-account row, not the panel itself.
    expect(document.activeElement?.textContent).toContain("Alex");
  });

  it("opens above a wide Home dock row at 1050px and stays inside the viewport", async () => {
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 1050 });
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 720 });
    anchor = { x: 24, y: 560, width: 336, height: 48 };
    await render(<Harness placement="above" align="start" />);
    await click(opener());

    const panel = popup()!;
    expect(panel.dataset.placement).toBe("top");
    expect(panel.style.width).toBe("320px");
    expect(Number.parseFloat(panel.style.left)).toBe(24);
    expect(720 - Number.parseFloat(panel.style.bottom)).toBe(anchor.y - 8);
    expect(Number.parseFloat(panel.style.left) + 320).toBeLessThanOrEqual(1050);
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(dialog.textContent).toContain("Steve");
  });

  it("switches accounts through select_account and returns focus to the opener", async () => {
    await render(<Harness />);
    await click(opener());
    await click(button("Alex"));

    expect(commandMock).toHaveBeenCalledWith("select_account", { accountId: "other" });
    expect(reloadMock).toHaveBeenCalledTimes(1);
    expect(opener().getAttribute("aria-expanded")).toBe("false");
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(document.activeElement).toBe(opener());
  });

  it("opens the unchanged LoginDialog for Sign in again", async () => {
    launcherState.current = {
      ...(launcherState.current ?? {}),
      activeAccount: { ...currentAccount, expiresAt: 1 },
    };
    await render(<Harness />);
    await click(opener());
    await click(button("Sign in again"));
    expect(document.querySelector('[data-testid="login-dialog"]')).not.toBeNull();
    expect(opener().getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(opener());
  });

  it("opens the unchanged LoginDialog for Add account", async () => {
    await render(<Harness />);
    await click(opener());
    await click(button("Add account"));
    expect(document.querySelector('[data-testid="login-dialog"]')).not.toBeNull();
    expect(opener().getAttribute("aria-expanded")).toBe("false");
  });

  it("hands account management to the shell and closes the layer", async () => {
    await render(<Harness />);
    await click(opener());
    await click(button("Manage accounts and skins"));

    expect(manageMock).toHaveBeenCalledTimes(1);
    expect(opener().getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(opener());
  });

  it("keeps the layer open and announces a failed switch", async () => {
    commandMock.mockRejectedValueOnce(new Error("fixture rejection"));
    await render(<Harness />);
    await click(opener());
    await click(button("Alex"));

    expect(opener().getAttribute("aria-expanded")).toBe("true");
    expect(popup()).not.toBeNull();
    expect(document.querySelector('[role="dialog"] [role="alert"]')).not.toBeNull();
  });
});
