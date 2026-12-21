// @vitest-environment jsdom
import { act, createElement, useEffect, useState, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { readFileSync } from "node:fs";
import { parse, type Rule } from "postcss";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { command, defaults, type Config } from "../lib/launcher";
import type { LauncherContextValue } from "./controller/types";
import { createLauncherI18n, type LauncherI18n } from "../i18n";
import { publishIntroStage } from "../components/world/introStage";
import { publishWorldAvailability } from "../components/world/worldAvailability";
import { WORLD_INTRO_REPLAY_EVENT } from "../components/world/worldReplay";
import { FirstRunTour } from "./FirstRunTour";
import { updateTourDue } from "./UpdateTour";
import { ShortcutHelp } from "./ShortcutHelp";
import type { NavigationPage } from "./FloatingNav";

const allPages = new Set<NavigationPage>(["home", "library", "discover", "multiplayer", "downloads", "accounts", "settings"]);
const tourSheet = parse(readFileSync("src/app/tour.css", "utf8"));
function tourDeclarations(selector: string) {
  const found: Record<string, string> = {};
  tourSheet.walkRules((rule: Rule) => {
    if (rule.parent?.type === "atrule" && (rule.parent as { name?: string }).name === "media") return;
    if (!rule.selectors.some((item) => item.trim() === selector)) return;
    rule.walkDecls((declaration) => { found[declaration.prop] = declaration.value; });
  });
  return found;
}

const state = vi.hoisted(() => ({
  launcher: null as unknown as LauncherContextValue,
  desktop: false,
  appearance: { effects: "full" as "full" | "lite", accentColor: "#0078d4", resolvedTheme: "dark" as "dark" | "light", reducedMotion: true, highContrast: false },
  motionTier: { tier: "none" as "full" | "fade" | "none", sceneStatic: true },
}));
vi.mock("./controller/LauncherProvider", () => ({ useLauncher: () => state.launcher }));
vi.mock("../lib/launcher", async importOriginal => ({
  ...await importOriginal<typeof import("../lib/launcher")>(),
  command: vi.fn(),
  get desktop() { return state.desktop; },
}));
vi.mock("./AppearanceProvider", () => ({
  useAppearance: () => state.appearance,
  useOptionalAppearance: () => state.appearance,
}));
vi.mock("../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: ReactNode; className?: string }) => createElement("div", { className }, children),
}));
vi.mock("../design/useMotionTier", () => ({ useMotionTier: () => state.motionTier }));

type LauncherStub = Pick<
  LauncherContextValue,
  "bootstrapped" | "config" | "data" | "setConfig" | "saveConfig" | "setTourCompleted" | "reload" | "refresh"
>;

let i18n: LauncherI18n;
let root: Root;
let container: HTMLDivElement;
let main: HTMLElement;

function installLauncher({ bootstrapped = true, tourCompleted = false }: { bootstrapped?: boolean; tourCompleted?: boolean } = {}): LauncherStub {
  const config: Config = { ...defaults, tourCompleted, tourVersion: tourCompleted ? "0.8" : undefined };
  const stub: LauncherStub = {
    bootstrapped,
    config,
    data: { config, accounts: [], instances: [], installedVersions: [], capabilities: {} },
    setConfig: vi.fn((next: Config) => {
      stub.config = next;
    }),
    saveConfig: vi.fn(async (next: Config) => {
      stub.config = next;
      return next;
    }),
    setTourCompleted: vi.fn(),
    refresh: vi.fn(async () => true),
    reload: vi.fn(async () => {}),
  };
  vi.mocked(stub.setTourCompleted).mockImplementation(async (completed: boolean) => {
    const next = { ...stub.config, tourCompleted: completed, tourVersion: completed ? "0.8" : undefined };
    stub.config = next;
    return next;
  });
  vi.mocked(command).mockImplementation(async (name) => name === "get_config" ? stub.config : undefined);
  state.launcher = stub as unknown as LauncherContextValue;
  return stub;
}

async function render(element: ReactNode) {
  await act(async () => root.render(createElement(I18nextProvider, { i18n }, element)));
}

function tour(): HTMLElement | null {
  return container.querySelector<HTMLElement>(".vx-tour__card");
}

function tourButton(label: string): HTMLButtonElement {
  const card = tour();
  if (!card) throw new Error("The tour is not open");
  const button = [...card.querySelectorAll("button")].find((candidate) =>
    candidate.textContent?.trim() === label || candidate.getAttribute("aria-label") === label);
  if (!button) throw new Error(`Missing tour button: ${label}`);
  return button;
}

async function click(element: HTMLElement) {
  await act(async () => {
    element.click();
    await Promise.resolve();
  });
}

async function pressKey(key: string, init: KeyboardEventInit = {}) {
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init }));
  });
}

function ReopenHarness() {
  const [helpOpen, setHelpOpen] = useState(false);
  const [reopen, setReopen] = useState(false);
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.key !== "F1") return;
      event.preventDefault();
      setHelpOpen(true);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
  return (
    <>
      <FirstRunTour reopen={reopen} onDismissed={() => setReopen(false)} />
      <main><button type="button">Launch</button></main>
      <ShortcutHelp
        open={helpOpen}
        onOpenChange={setHelpOpen}
        onShowTour={() => setReopen(true)}
        implemented={allPages}
      />
    </>
  );
}

let restoreDialogMethods: (() => void) | null = null;

function installChromiumDialog() {
  const proto = HTMLDialogElement.prototype;
  const showModal = Object.getOwnPropertyDescriptor(proto, "showModal");
  const close = Object.getOwnPropertyDescriptor(proto, "close");
  const opener = new WeakMap<HTMLDialogElement, HTMLElement | null>();
  Object.defineProperty(proto, "showModal", {
    configurable: true,
    writable: true,
    value(this: HTMLDialogElement) {
      opener.set(this, document.activeElement instanceof HTMLElement ? document.activeElement : null);
      this.setAttribute("open", "");
    },
  });
  Object.defineProperty(proto, "close", {
    configurable: true,
    writable: true,
    value(this: HTMLDialogElement) {
      this.removeAttribute("open");
      const previous = opener.get(this);
      if (previous?.isConnected) previous.focus();
      window.setTimeout(() => this.dispatchEvent(new Event("close")), 0);
    },
  });
  restoreDialogMethods = () => {
    if (showModal) Object.defineProperty(proto, "showModal", showModal);
    else Reflect.deleteProperty(proto, "showModal");
    if (close) Object.defineProperty(proto, "close", close);
    else Reflect.deleteProperty(proto, "close");
    restoreDialogMethods = null;
  };
}

async function openHelpFromKeyboard(launch: HTMLButtonElement) {
  await act(async () => launch.focus());
  expect(document.activeElement).toBe(launch);
  await pressKey("F1");
  const dialog = document.querySelector<HTMLDialogElement>("dialog.vx-shortcuts-dialog")!;
  expect(dialog).not.toBeNull();
  expect(dialog.open).toBe(true);
  return dialog;
}

function showTourAgain(dialog: HTMLDialogElement): HTMLButtonElement {
  const button = [...dialog.querySelectorAll<HTMLButtonElement>("button")]
    .find((candidate) => candidate.textContent?.trim() === "Open welcome setup");
  if (!button) throw new Error("Missing Open welcome setup");
  return button;
}

beforeEach(async () => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  state.appearance = { effects: "full", accentColor: "#0078d4", resolvedTheme: "dark", reducedMotion: true, highContrast: false };
  state.motionTier = { tier: "none", sceneStatic: true };
  publishWorldAvailability("unknown");
  i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  main = document.createElement("main");
  main.id = "main-content";
  main.tabIndex = -1;
  document.body.append(main);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  restoreDialogMethods?.();
  publishWorldAvailability("unknown");
  container.remove();
  main.remove();
  document.querySelectorAll("dialog").forEach((dialog) => dialog.remove());
  state.desktop = false;
  vi.mocked(command).mockReset();
  vi.clearAllMocks();
  vi.restoreAllMocks();
});

describe("Aurora update tour", () => {
  it("only crosses from completed 0.7 profiles to the 0.8 release family", () => {
    for (const version of ["0.8.0-beta.1", "0.8.0-beta.2", "0.8.0", "0.8.4+build"]) {
      expect(updateTourDue({ tourCompleted: true }, version)).toBe(true);
      expect(updateTourDue({ tourCompleted: true, tourVersion: "0.7.5" }, version)).toBe(true);
      for (const tourVersion of ["0.6", "0.8", "0.8.0-beta.1", "0.8.2", "0.9", "1.0"]) {
        expect(updateTourDue({ tourCompleted: true, tourVersion }, version)).toBe(false);
      }
      expect(updateTourDue({ tourCompleted: false }, version)).toBe(false);
      expect(updateTourDue({}, version)).toBe(false);
    }
    for (const version of ["0.7.2", "0.9.0", "1.0.0"]) {
      expect(updateTourDue({ tourCompleted: true }, version)).toBe(false);
    }
  });

  it("defers before opening, never edits settings and acknowledges the update once", async () => {
    const stub = installLauncher({ tourCompleted: true });
    delete stub.config.tourVersion;
    const before = { ...stub.config };
    await render(<FirstRunTour deferUpdate />);
    expect(tour()).toBeNull();
    expect(stub.setTourCompleted).not.toHaveBeenCalled();
    await render(<FirstRunTour />);
    expect(tour()?.dataset.tourTotal).toBe("2");
    expect(tour()?.textContent).toContain("Quick Play");
    expect(tour()?.textContent).toContain("Streaming replies");
    expect(tour()?.textContent).toContain("Launch progress");
    await click(tourButton("Next"));
    expect(tour()?.querySelector('[data-launch-step="files"]')).not.toBeNull();
    await click(tourButton("Back"));
    await click(tourButton("Next"));
    await click(tourButton("Done"));
    expect(stub.config).toEqual({ ...before, tourVersion: "0.8" });
    expect(stub.saveConfig).not.toHaveBeenCalled();
    expect(stub.setConfig).not.toHaveBeenCalled();
    expect(command).not.toHaveBeenCalled();
    await render(<FirstRunTour key="reopen" />);
    expect(tour()).toBeNull();
    expect(stub.setTourCompleted).toHaveBeenCalledTimes(1);
  });

  it("does not repeat after closing the window on the first update card", async () => {
    const stub = installLauncher({ tourCompleted: true });
    stub.config.tourVersion = "0.7";
    await render(<FirstRunTour />);
    expect(tour()?.dataset.tourKind).toBe("update");
    expect(stub.config.tourVersion).toBe("0.8");
    await render(<FirstRunTour key="new-window" />);
    expect(tour()).toBeNull();
    expect(stub.setTourCompleted).toHaveBeenCalledTimes(1);
  });

  it("retries a failed acknowledgement on Skip without reopening the card", async () => {
    const stub = installLauncher({ tourCompleted: true });
    stub.config.tourVersion = "0.7";
    vi.mocked(stub.setTourCompleted).mockRejectedValueOnce(new Error("write failed"));
    await render(<FirstRunTour />);
    await click(tourButton("Skip"));
    expect(stub.config.tourVersion).toBe("0.8");
    expect(tour()).toBeNull();
    expect(stub.setTourCompleted).toHaveBeenCalledTimes(2);
  });

  it("waits for the native activity snapshot and ignores late idle results", async () => {
    state.desktop = true;
    const stub = installLauncher({ tourCompleted: true });
    stub.config.tourVersion = "0.7";
    let complete!: (value: unknown) => void;
    vi.mocked(command).mockImplementationOnce(() => new Promise(resolve => { complete = resolve; }));
    await render(<FirstRunTour />);
    expect(tour()).toBeNull();
    await render(<FirstRunTour deferUpdate />);
    await act(async () => { complete({ download: "idle" }); });
    expect(tour()).toBeNull();
    vi.useFakeTimers();
    try {
      vi.mocked(command)
        .mockResolvedValueOnce({ download: "installing" })
        .mockResolvedValueOnce({ download: "idle", busy: "update.gameRunning" })
        .mockResolvedValueOnce({ download: "idle" });
      await render(<FirstRunTour />);
      expect(tour()).toBeNull();
      await act(async () => { await vi.advanceTimersByTimeAsync(1500); });
      expect(tour()).toBeNull();
      await act(async () => { await vi.advanceTimersByTimeAsync(1500); });
      expect(tour()?.dataset.tourKind).toBe("update");
      await click(tourButton("Next"));
      await pressKey("Escape");
      expect(stub.config.tourVersion).toBe("0.8");
      expect(tour()).toBeNull();
      expect(document.activeElement).toBe(main);
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps manual setup and factory reset on the five original steps", async () => {
    const stub = installLauncher({ tourCompleted: true });
    stub.config.tourVersion = "0.7";
    await render(<FirstRunTour />);
    await click(tourButton("Skip"));
    await render(<FirstRunTour reopen />);
    expect(tour()?.dataset.tourTotal).toBe("5");
    await click(tourButton("Skip"));
    stub.config = { ...defaults };
    await render(<FirstRunTour />);
    expect(tour()?.dataset.tourKind).toBe("setup");
  });
});

describe("FirstRunTour", () => {
  it("appears after the first successful bootstrap until completed", async () => {
    const stub = installLauncher({ bootstrapped: false, tourCompleted: false });
    await render(createElement(FirstRunTour));
    expect(tour()).toBeNull();

    stub.bootstrapped = true;
    await render(createElement(FirstRunTour));
    expect(tour()).not.toBeNull();
    expect(tour()?.textContent).toContain("Step 1 of 5");
    expect(tour()?.getAttribute("data-tour-total")).toBe("5");

    stub.config = { ...stub.config, tourCompleted: true, tourVersion: "0.8" };
    await render(createElement(FirstRunTour));
    expect(tour()).toBeNull();
  });

  it("moves through all 5 OOBE steps, introduces Lumen and finishes via tour-only command when unmodified", async () => {
    const stub = installLauncher();
    await render(createElement(FirstRunTour));

    expect(tour()?.textContent).toContain("Step 1 of 5");
    await click(tourButton("Next"));
    expect(tour()?.textContent).toContain("Step 2 of 5");
    await click(tourButton("Back"));
    expect(tour()?.textContent).toContain("Step 1 of 5");

    await click(tourButton("Next"));
    await click(tourButton("Next"));
    expect(tour()?.textContent).toContain("Step 3 of 5");
    await click(tourButton("Next"));
    expect(tour()?.textContent).toContain("Step 4 of 5");
    expect(tour()?.textContent).toContain("Lumen");
    expect(tour()?.textContent).toContain("Use your provider’s API key");
    expect(tour()?.textContent).toContain("read-only by default");
    expect(tour()?.textContent).toContain("The access level you choose determines which changes need your confirmation.");
    await click(tourButton("Next"));
    expect(tour()?.textContent).toContain("Step 5 of 5");
    await click(tourButton("Start using Voxelight"));

    expect(tour()).toBeNull();
    expect(stub.setTourCompleted).toHaveBeenCalledTimes(1);
    expect(stub.setTourCompleted).toHaveBeenCalledWith(true);
    expect(stub.saveConfig).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(main);
  });

  it("shows Java detection in progress and the result while the proxy check is still pending", async () => {
    installLauncher();
    state.desktop = true;
    let finishJava!: () => void;
    const java = new Promise((resolve) => {
      finishJava = () => resolve([{ path: "java", version: "21", major: 21, is64bit: true }]);
    });
    vi.mocked(command).mockImplementation(async (name) => {
      if (name === "detect_java") return java;
      if (name === "detect_local_proxies") return new Promise(() => {});
      return null;
    });
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    await click(tourButton("Next"));

    expect.soft(tour()?.textContent).toContain("Checking for installed runtimes…");
    expect.soft(tour()?.textContent).not.toContain("No local Java");
    await act(async () => finishJava());
    expect(tour()?.textContent).toContain("Java runtimes found: 1 (up to Java 21)");
    expect(tourButton("Re-scan").disabled).toBe(false);
  });

  it.each([
    ["http", "proxy.example", "127.0.0.1", false],
    ["https", "127.0.0.1", "127.0.0.1", false],
    ["http", " 127.0.0.1 ", "127.0.0.1", true],
    ["http", "[0:0:0:0:0:0:0:1]", "[::1]", true],
    ["http", "[::1]", "[0:0:0:0:0:0:0:1]", true],
    ["http", "[::2]", "[::1]", false],
  ] as const)("matches %s://%s against detected host %s on the same port", async (proxyScheme, proxyHost, host, matches) => {
    const stub = installLauncher();
    Object.assign(stub.config, { proxyMode: "custom", proxyScheme, proxyHost, proxyPort: 7890 });
    state.desktop = true;
    const local = { scheme: "http", host, port: 7890, url: `http://${host}:7890`, label: "HTTPS_PROXY", source: "environment" };
    vi.mocked(command).mockImplementation(async (name) => {
      if (name === "detect_local_proxies") return { systemProxy: null, candidates: [local] };
      return name === "detect_java" ? [] : null;
    });
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    if (!matches) {
      expect(tour()?.textContent).toContain(local.url);
      await click(tourButton("Use proxy"));
    }
    expect(tourButton("Selected").disabled).toBe(true);
  });

  it.each([
    ["environment", "corp.example", "HTTPS_PROXY", "Environment variable HTTPS_PROXY specifies the proxy http://corp.example:8080."],
    ["windowsSystem", "127.0.0.1", "Windows", "Detected local proxy http://127.0.0.1:8080 (Windows)."],
    ["localPort", "127.0.0.1", "", "Detected local proxy http://127.0.0.1:8080."],
  ])("identifies a proxy from %s alongside a custom proxy", async (source, host, label, message) => {
    const stub = installLauncher();
    Object.assign(stub.config, { proxyMode: "custom", proxyScheme: "http", proxyHost: "other.example", proxyPort: 8080 });
    state.desktop = true;
    const candidate = { source, host, label, scheme: "http", port: 8080, url: `http://${host}:8080` };
    vi.mocked(command).mockImplementation(async name => {
      if (name === "detect_local_proxies") return { systemProxy: null, candidates: [candidate] };
      return name === "detect_java" ? [] : null;
    });
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    expect(tour()?.textContent).toContain("http://other.example:8080");
    expect(tour()?.textContent).toContain(message);
  });

  it("reports a direct connection when proxies are off even if Windows has a proxy", async () => {
    const stub = installLauncher();
    stub.config.proxyMode = "none";
    state.desktop = true;
    vi.mocked(command).mockImplementation(async name => {
      if (name === "detect_local_proxies") return { systemProxy: { url: "http://proxy.example:7890" }, candidates: [] };
      return name === "detect_java" ? [] : null;
    });
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    expect(tour()?.textContent).not.toContain("proxy.example");
    expect(tour()?.textContent).toContain("Proxy off. Connecting directly.");
  });

  it("opens Settings > Lumen from Set up now after the first run ends", async () => {
    const stub = installLauncher();
    const onSetUpLumen = vi.fn();
    await render(createElement(FirstRunTour, { onSetUpLumen }));

    await click(tourButton("Next"));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    const card = tour()!;
    expect(card.textContent).toContain("Step 4 of 5");
    expect(card.querySelector('[role="status"][aria-live="polite"]')?.textContent).toContain("Meet Lumen");
    const setUp = tourButton("Set up now");
    expect(setUp.disabled).toBe(false);
    expect([...card.querySelectorAll("button")].some((button) => button.textContent?.trim() === "Later")).toBe(false);

    await click(setUp);
    expect(onSetUpLumen).toHaveBeenCalledTimes(1);
    expect(tour()).toBeNull();
    expect(stub.setTourCompleted).toHaveBeenCalledWith(true);
    expect(stub.saveConfig).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(main);
  });

  it("goes back to a step already seen from its square in the head, never ahead", async () => {
    installLauncher();
    await render(createElement(FirstRunTour));
    const head = () => tour()!.querySelector(".vx-setup-progress")!;
    const reachable = () => [...head().querySelectorAll("button")].map((button) => button.textContent);
    expect(reachable()).toEqual([]);

    await click(tourButton("Next"));
    await click(tourButton("Next"));
    expect(reachable()).toEqual(["Look", "Player"]);
    expect(head().querySelector('[aria-current="step"]')?.textContent).toBe("Runtime");

    await click(tourButton("Look"));
    expect(tour()!.getAttribute("data-tour-step")).toBe("1");
    // The steps seen on the way stay open; Lumen and Ready are still ahead.
    expect(reachable()).toEqual(["Player", "Runtime"]);
    await click(tourButton("Runtime"));
    expect(tour()!.getAttribute("data-tour-step")).toBe("3");
  });

  it("signs in over the setup and keeps the setup where it was", async () => {
    installLauncher();
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    expect(document.querySelector("dialog")).toBeNull();

    await click(tourButton("Sign in"));
    const dialog = document.querySelector("dialog");
    expect(dialog).not.toBeNull();
    expect(dialog!.closest(".vx-tour")).not.toBeNull();
    expect(tour()!.getAttribute("data-tour-step")).toBe("2");
  });

  it("leads on to installing a first version from the last step when there is none", async () => {
    const stub = installLauncher();
    const onInstallVersion = vi.fn();
    await render(createElement(FirstRunTour, { onInstallVersion }));
    for (let step = 1; step < 5; step += 1) await click(tourButton("Next"));
    expect(tour()!.querySelector(".vx-oobe__chips")).toBeNull();

    await click(tourButton("Create instance"));
    expect(onInstallVersion).toHaveBeenCalledTimes(1);
    expect(tour()).toBeNull();
    expect(stub.setTourCompleted).toHaveBeenCalledWith(true);
  });

  it("sums up the choices instead once a version is installed", async () => {
    const stub = installLauncher();
    stub.data = { ...stub.data!, instances: [{ id: "a", name: "Aurora", versionId: "1.21.4" } as never] };
    await render(createElement(FirstRunTour, { onInstallVersion: vi.fn() }));
    for (let step = 1; step < 5; step += 1) await click(tourButton("Next"));
    expect(() => tourButton("Create instance")).toThrow();
    expect(tour()!.querySelector(".vx-oobe__chips")).not.toBeNull();
  });

  it("moves to the final step with Next without opening Settings", async () => {
    const stub = installLauncher();
    const onSetUpLumen = vi.fn();
    await render(createElement(FirstRunTour, { onSetUpLumen }));

    await click(tourButton("Next"));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    expect(tour()?.textContent).toContain("Step 4 of 5");
    // A press on Next leaves focus on it, and the same button becomes Finish.
    const next = tourButton("Next");
    next.focus();
    await click(next);

    expect(tour()?.textContent).toContain("Step 5 of 5");
    expect(onSetUpLumen).not.toHaveBeenCalled();
    expect(stub.setTourCompleted).not.toHaveBeenCalled();
    expect(tourButton("Start using Voxelight")).toBe(next);
    expect(document.activeElement).toBe(tourButton("Start using Voxelight"));
  });

  it("hides Skip and ignores Escape on the final step while keeping Back and Finish", async () => {
    const stub = installLauncher();
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    await click(tourButton("Next"));

    const card = tour()!;
    expect(card.textContent).toContain("Step 5 of 5");
    expect([...card.querySelectorAll("button")].some((button) => button.textContent?.trim() === "Skip")).toBe(false);
    expect(tourButton("Back").disabled).toBe(false);
    expect(tourButton("Start using Voxelight")).toBeDefined();

    // Esc cannot discard the appearance choice on the last step.
    await pressKey("Escape");
    expect(tour()).not.toBeNull();
    expect(stub.setTourCompleted).not.toHaveBeenCalled();

    await click(tourButton("Start using Voxelight"));
    expect(tour()).toBeNull();
    expect(stub.setTourCompleted).toHaveBeenCalledWith(true);
  });

  it("keeps Escape and focus containment working on the Lumen step", async () => {
    const stub = installLauncher();
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    expect(tour()?.textContent).toContain("Step 4 of 5");
    expect(tour()?.contains(document.activeElement)).toBe(true);
    expect(tourButton("Set up now").tabIndex).toBe(0);

    await pressKey("Escape");
    expect(tour()).toBeNull();
    expect(stub.setTourCompleted).toHaveBeenCalledWith(true);
    expect(document.activeElement).toBe(main);
  });

  it("keeps appearance previews across intro replay so Skip reverts and Finish persists them", async () => {
    const stub = installLauncher();
    await render(createElement(FirstRunTour));

    async function replayIntro(reopen = false) {
      await render(createElement(FirstRunTour, { reopen }));
      await act(async () => publishIntroStage("word", "replay"));
      expect(tour()).toBeNull();
      await act(async () => publishIntroStage("off"));
      expect(tour()).not.toBeNull();
    }

    await click(tourButton("Massif"));
    expect(stub.setConfig).toHaveBeenCalledWith(expect.objectContaining({ worldScene: "massif" }));
    const callsAfterMassif = vi.mocked(stub.setConfig).mock.calls.length;
    // Re-clicking the active option must not churn preview state.
    await click(tourButton("Massif"));
    expect(stub.setConfig).toHaveBeenCalledTimes(callsAfterMassif);
    await replayIntro();
    await click(tourButton("Skip"));
    expect(stub.setConfig).toHaveBeenLastCalledWith(expect.objectContaining({ worldScene: "horizon" }));
    expect(stub.saveConfig).not.toHaveBeenCalled();

    // Reopen and persist an appearance change + download source change on Finish.
    await render(createElement(FirstRunTour, { reopen: true }));
    await click(tourButton("Massif"));
    await replayIntro(true);
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    await click(tourButton("BMCLAPI"));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    await click(tourButton("Start using Voxelight"));

    expect(stub.saveConfig).toHaveBeenCalledWith(
      expect.objectContaining({ worldScene: "massif" }),
      { appearancePatch: { worldScene: "massif" } },
    );
    expect(stub.saveConfig).toHaveBeenCalledWith(
      expect.objectContaining({ downloadSource: "bmclapi" }),
      { preserveAppearance: true },
    );
    expect(stub.setTourCompleted).toHaveBeenCalledWith(true);
  });

  it("skips with the Skip button and records completion without a whole-config save", async () => {
    const stub = installLauncher();
    await render(createElement(FirstRunTour));

    await click(tourButton("Skip"));
    expect(tour()).toBeNull();
    expect(stub.setTourCompleted).toHaveBeenCalledTimes(1);
    expect(stub.setTourCompleted).toHaveBeenCalledWith(true);
    expect(stub.saveConfig).not.toHaveBeenCalled();
  });

  it("skips with Escape and returns focus to the main content", async () => {
    const stub = installLauncher();
    await render(createElement(FirstRunTour));
    expect(tour()?.contains(document.activeElement)).toBe(true);

    await pressKey("Escape");
    expect(tour()).toBeNull();
    expect(stub.setTourCompleted).toHaveBeenCalledTimes(1);
    expect(stub.saveConfig).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(main);
  });

  it("opens on the step title, keeps reading order from it and traps Tab inside the card", async () => {
    installLauncher();
    await render(createElement(FirstRunTour));
    const card = tour()!;
    const heading = card.querySelector<HTMLElement>("h2.vx-tour__heading")!;
    // The title takes focus so the card frame never shows a focus ring.
    expect(document.activeElement).toBe(heading);
    expect(heading.tabIndex).toBe(-1);

    // Tab from the title reaches the first control after it (the chosen theme
    // on the first step), not Skip above it.
    await pressKey("Tab");
    expect(document.activeElement).toBe(card.querySelector('.vx-oobe__tiles [role="radio"][aria-checked="true"]'));
    expect(heading.compareDocumentPosition(document.activeElement!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    // Shift+Tab from the title reaches Skip, the control just before it.
    await act(async () => heading.focus());
    await pressKey("Tab", { shiftKey: true });
    expect(document.activeElement).toBe(tourButton("Skip"));

    // Only the ends wrap.
    await pressKey("Tab", { shiftKey: true });
    expect(document.activeElement).toBe(tourButton("Next"));
    await pressKey("Tab");
    expect(document.activeElement).toBe(tourButton("Skip"));

    // From the card frame, Tab enters the controls from the matching end.
    await act(async () => card.focus());
    await pressKey("Tab");
    expect(document.activeElement).toBe(tourButton("Skip"));
    await act(async () => card.focus());
    await pressKey("Tab", { shiftKey: true });
    expect(document.activeElement).toBe(tourButton("Next"));
  });

  it("anchors the 600 card on the reading-page left edge with a fixed header and footer", () => {
    const card = tourDeclarations(".vx-tour__card");
    expect(card["--tour-top"]).toBe("calc(var(--shell-height, 82px) + var(--space-5))");
    expect(card["--tour-gutter"]).toBe("max(var(--space-5), calc((100vw - var(--content-max)) / 2 + var(--space-6)))");
    expect(card["--tour-room"]).toBe("calc(100dvh - var(--tour-top) - var(--space-5))");
    expect(card.width).toBe("min(600px, calc(100vw - var(--space-6)))");
    // One height for every step: Next stays under the pointer from step to step.
    expect(card["block-size"]).toBe("min(648px, var(--tour-room))");
    expect(card["inset-block-start"]).toBe("var(--tour-top)");
    expect(card["inset-inline-start"]).toBe("var(--tour-gutter)");
    expect(tourDeclarations(".vx-tour__head")["block-size"]).toBe("var(--space-8)");
    expect(tourDeclarations(".vx-tour__scroll").overflow).toBe("auto");
    // The footer sits on the card's bottom edge, outside the scrolling body.
    expect(tourDeclarations(".vx-tour__actions")["block-size"]).toBe("var(--space-8)");
    expect(tourDeclarations(".vx-tour__heading:focus").outline).toBe("none");
    // The dock and Recent step back so the card cannot overlap them at 1050.
    const raw = readFileSync("src/app/tour.css", "utf8").replace(/\s+/g, " ");
    expect(raw).toContain(':root:has(.vx-tour[data-present="true"]) :is(.vx-home__stage, .vx-home-hotbar) { opacity: 0; visibility: hidden; transition: none; }');
  });

  it("says each thing once: no second brand beside the bar's, no summary of the switches under it", async () => {
    installLauncher();
    await render(createElement(FirstRunTour));
    const card = tour()!;
    // The head is the way through the five steps, then Skip.
    expect(card.querySelector(".vx-tour__head")!.textContent).toBe("LookPlayerRuntimeLumenReadySkip");
    expect(card.querySelector(".vx-setup-progress")?.getAttribute("aria-label")).toBe("Step 1 of 5");
    for (const label of ["Horizon", "Follow system"]) {
      const named = [...card.querySelectorAll(".vx-tour__scroll *")].filter((item) => !item.children.length && item.textContent === label);
      expect(named.every((item) => item.closest("button")), label).toBe(true);
    }
  });

  it("lays every box on the card in the glass's own layer, and keeps the sunken well for the solid material", () => {
    expect(tourDeclarations(".vx-oobe__panel").background).toBe("var(--well-fill)");
    const layered = ':root[data-inner-material="layered"]:where(:not([data-high-contrast="true"])) .vx-oobe__panel';
    expect(tourDeclarations(layered).background).toBeUndefined();
    expect(tourDeclarations(layered)["box-shadow"]).toContain("var(--edge-layer-inner)");
    // A path is a row in the checks, never a box of its own.
    expect(tourDeclarations(".vx-oobe__path-row").background).toBeUndefined();
    const source = readFileSync("src/app/FirstRunTour.tsx", "utf8");
    expect(source).not.toContain("vx-well");
    expect(source).not.toContain("Later");
  });

  it("keeps static summaries neutral and draws pixel squares instead of dots", () => {
    const chip = tourDeclarations(".vx-oobe__chip");
    expect(chip.background).toBe("var(--fill-hover)");
    expect(chip.border).toBe("1px solid var(--border-subtle)");
    expect(chip["border-radius"]).toBe("var(--radius-pill)");
    expect(tourDeclarations(".vx-oobe__lumen-points li::before")["border-radius"]).toBe("0");
  });

  it("lists the five destinations and the three bar layers with the bar's icons", async () => {
    installLauncher();
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    await click(tourButton("Next"));

    const card = tour()!;
    expect([...card.querySelectorAll("[data-tour-destination]")].map((row) => row.getAttribute("data-tour-destination")))
      .toEqual(["home", "library", "discover", "multiplayer", "settings"]);
    expect([...card.querySelectorAll("[data-tour-layer]")].map((row) => row.getAttribute("data-tour-layer")))
      .toEqual(["search", "downloads", "accounts"]);
    for (const label of ["Home", "Library", "Discover", "Multiplayer", "Settings", "Search", "Downloads", "Players"]) {
      expect(card.textContent).toContain(label);
    }
    // Globe is the bar's own Discover icon, not a second compass idiom.
    expect(card.querySelector('[data-tour-destination="discover"] svg')?.getAttribute("class") ?? "").toContain("lucide-globe");
    expect(card.querySelector(".vx-oobe__map-group + .vx-oobe__map-group h3")?.textContent).toBe("Bar shortcuts");
  });

  it("does not pull focus away from page controls the user can still use", async () => {
    installLauncher();
    const pageControl = document.createElement("input");
    pageControl.setAttribute("aria-label", "Discover search");
    main.append(pageControl);
    await render(createElement(FirstRunTour));

    await act(async () => pageControl.focus());
    expect(document.activeElement).toBe(pageControl);

    await act(async () => pageControl.blur());
    expect(document.activeElement).not.toBe(tour());
  });

  it("moves focus from the disabled Back button to Next", async () => {
    installLauncher();
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));

    const back = tourButton("Back");
    await act(async () => {
      back.focus();
      back.click();
      await Promise.resolve();
    });

    expect(back.disabled).toBe(true);
    expect(tour()?.textContent).toContain("Step 1 of 5");
    expect(document.activeElement).toBe(tourButton("Next"));
  });

  it("reports a failed refresh separately after adding an offline player", async () => {
    const launcher = installLauncher();
    vi.mocked(launcher.refresh).mockResolvedValue(false);
    vi.mocked(launcher.reload).mockRejectedValue({ code: "auth.offlineNameInvalid" });
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    const input = tour()!.querySelector("input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "Aurora");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    vi.mocked(command).mockResolvedValueOnce([]);
    await click(tourButton("Add player"));
    expect(tour()?.textContent).toContain(i18n.t("shell:tour.oobe.account.added", { name: "Aurora" }));
    expect(tour()!.querySelector('[role="alert"]')).toBeNull();
    expect(launcher.refresh).toHaveBeenCalledOnce();
    await act(async () => { await i18n.changeLanguage("zh-CN"); });
    expect(tour()?.textContent).toContain(i18n.t("shell:tour.oobe.account.added", { name: "Aurora" }));
  });

  it("points to the Minecraft store beside the offline name until a Microsoft account is added", async () => {
    installLauncher();
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    const link = tour()!.querySelector<HTMLAnchorElement>('a[href^="https://www.minecraft.net/"]');
    expect(link?.textContent).toBe("Buy on minecraft.net");
    expect(link?.closest(".vx-oobe__field")?.textContent).toContain("Don't own Minecraft yet?");
  });

  it("stops pointing to the store once a Microsoft account is in the list", async () => {
    const launcher = installLauncher();
    launcher.data!.accounts = [{ id: "1", username: "Aurora", type: "microsoft", isSelected: true }] as never;
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    expect(tour()!.querySelector(".vx-purchase-note")).toBeNull();
  });

  it("distinguishes a duplicate offline player from a malformed name", async () => {
    installLauncher();
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    const input = tour()!.querySelector("input")!;
    const submit = async (name: string) => {
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, name);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await click(tourButton("Add player"));
      return tour()!.querySelector('[role="alert"]')?.textContent;
    };
    expect(await submit("!")).toContain("Use 3–16 characters");
    vi.mocked(command).mockRejectedValueOnce({ code: "auth.offlineAccountExists" });
    expect(await submit("Aurora")).toContain("This offline account already exists. Choose it from the account list.");
  });

  it("translates a retained Player error after changing the language on Look", async () => {
    installLauncher();
    await render(createElement(FirstRunTour));
    await click(tourButton("Next"));
    const input = tour()!.querySelector("input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "ab");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click(tourButton("Add player"));
    await click(tourButton("Back"));
    await act(async () => { await i18n.changeLanguage("zh-CN"); });
    await click(tourButton(i18n.t("shell:tour.next")));
    expect(tour()!.querySelector('[role="alert"]')?.textContent).toContain(i18n.t("shell:tour.oobe.account.invalidName"));
  });

  it("announces the newly selected step through a polite live region", async () => {
    installLauncher();
    await render(createElement(FirstRunTour));
    const card = tour()!;
    const live = card.querySelector<HTMLElement>('[role="status"][aria-live="polite"]');
    expect(live).not.toBeNull();
    expect(live?.textContent).toContain("Step 1 of 5");
    expect(live?.textContent).toContain("Make Voxelight your own");
    expect(card.getAttribute("aria-describedby")).toBe(card.querySelector(".vx-tour__body")?.id);

    await click(tourButton("Next"));
    expect(live?.textContent).toContain("Step 2 of 5");
    expect(live?.textContent).toContain("Player identity");
  });

  it("covers the page while it is open and gives it back before focus returns there", async () => {
    installLauncher();
    const page = document.createElement("div");
    page.className = "vx-app-body";
    main.before(page);
    page.append(main);
    await render(createElement(FirstRunTour));
    expect(tour()!.getAttribute("aria-modal")).toBe("true");
    expect(main.inert).toBe(true);
    await pressKey("Escape");
    expect(main.inert).toBe(false);
    expect(document.activeElement).toBe(main);
    page.replaceWith(main);
  });

  it("locks the title bar's pages but not its window buttons", async () => {
    installLauncher();
    const page = document.createElement("div");
    page.className = "vx-app-body";
    page.innerHTML = `<header class="vx-window-chrome"><div class="vx-window-chrome__bar"><div class="vx-window-chrome__identity"></div>
      <nav></nav><div class="vx-topbar"></div><div class="vx-window-chrome__controls"></div></div></header>`;
    document.body.append(page);
    try {
      await render(createElement(FirstRunTour));
      const locked = [...page.querySelectorAll<HTMLElement>("*")].filter((element) => element.inert).map((element) => element.className || element.localName);
      expect(locked).toEqual(["nav", "vx-topbar"]);
    } finally {
      page.remove();
    }
  });

  it("leaves the keyboard to a dialog that opened over it", async () => {
    const stub = installLauncher();
    await render(createElement(FirstRunTour));
    const dialog = document.createElement("dialog");
    dialog.innerHTML = "<button>Later</button>";
    dialog.setAttribute("open", "");
    document.body.append(dialog);
    const later = dialog.querySelector("button")!;
    later.focus();
    await pressKey("Tab");
    expect(document.activeElement).toBe(later);
    await pressKey("Escape");
    expect(tour()).not.toBeNull();
    expect(stub.setTourCompleted).not.toHaveBeenCalled();
    dialog.remove();
    await pressKey("Escape");
    expect(tour()).toBeNull();
  });

  async function chooseSecondSource() {
    for (let i = 0; i < 2; i += 1) await click(tourButton("Next"));
    const source = [...tour()!.querySelectorAll<HTMLButtonElement>("button[aria-pressed='false']")][0];
    await click(source);
    for (let i = 0; i < 2; i += 1) await click(tourButton("Next"));
  }

  it("keeps the client ID saved in Player when finishing with only a runtime change", async () => {
    const stub = installLauncher();
    await render(createElement(FirstRunTour));
    // The login dialog saved independently, even if refreshing the controller failed.
    vi.mocked(command).mockResolvedValue({ ...stub.config, microsoftClientId: "new-client" });
    await chooseSecondSource();
    await click(tourButton("Start using Voxelight"));
    expect(stub.config.microsoftClientId).toBe("new-client");
    expect(stub.config.downloadSource).not.toBe(defaults.downloadSource);
  });

  it("translates the retained save failure in the current language", async () => {
    const stub = installLauncher();
    vi.mocked(stub.saveConfig).mockRejectedValueOnce({ code: "proxy.invalidPort" });
    await render(createElement(FirstRunTour));
    await chooseSecondSource();
    await click(tourButton("Start using Voxelight"));
    await act(async () => { await i18n.changeLanguage("zh-CN"); });
    expect(tour()?.textContent).toContain(i18n.t("shell:errors.proxy.invalidPort"));
  });

  async function failLumenSave(visitReadyFirst = false) {
    const stub = installLauncher();
    const onSetUpLumen = vi.fn();
    vi.mocked(stub.saveConfig).mockRejectedValueOnce({ code: "config.busy", params: {} });
    await render(createElement(FirstRunTour, { onSetUpLumen }));
    await click(tourButton("Next"));
    await click(tourButton("Next"));
    await click(tourButton("BMCLAPI"));
    await click(tourButton("Next"));
    if (visitReadyFirst) {
      await click(tourButton("Next"));
      await click(tourButton("Back"));
    }
    await click(tourButton("Set up now"));
    expect(tour()!.querySelector("[role=alert]")?.textContent).toContain("Your choices are not saved yet.");
    expect(onSetUpLumen).not.toHaveBeenCalled();
    return { stub, onSetUpLumen };
  }

  it("keeps Next available after a failed Lumen save and finishes on Ready with the chosen source", async () => {
    const { stub, onSetUpLumen } = await failLumenSave();
    await click(tourButton("Next"));
    expect(tour()?.dataset.tourStep).toBe("5");
    expect(tour()?.querySelector("[role=alert]")).toBeNull();
    await click(tourButton("Start using Voxelight"));
    expect(stub.config.downloadSource).toBe("bmclapi");
    expect(stub.config.tourCompleted).toBe(true);
    expect(onSetUpLumen).not.toHaveBeenCalled();
  });

  it.each(["Back", "Ready"])("drops the failed Lumen destination when leaving via %s", async (button) => {
    const { onSetUpLumen } = await failLumenSave(true);
    await click(tourButton(button));
    expect(tour()?.querySelector("[role=alert]")).toBeNull();
    if (button === "Back") {
      expect(tourButton("Next").disabled).toBe(false);
      await click(tourButton("Ready"));
    }
    await click(tourButton("Start using Voxelight"));
    expect(tour()).toBeNull();
    expect(onSetUpLumen).not.toHaveBeenCalled();
  });

  it("retries a failed Lumen save on its own step and opens Lumen once", async () => {
    const { stub, onSetUpLumen } = await failLumenSave();
    await click(tourButton("Retry"));
    expect(stub.config.downloadSource).toBe("bmclapi");
    expect(onSetUpLumen).toHaveBeenCalledTimes(1);
    expect(tour()).toBeNull();
  });

  it("keeps choices that could not be saved, and saves them on Retry", async () => {
    const stub = installLauncher();
    vi.mocked(stub.saveConfig).mockRejectedValueOnce({ code: "operation.busy", params: {} });
    await render(createElement(FirstRunTour));
    await chooseSecondSource();
    await click(tourButton("Start using Voxelight"));
    expect(tour()).not.toBeNull();
    expect(tour()!.querySelector("[role=alert]")?.textContent).toContain("Your choices are not saved yet.");
    expect(stub.setTourCompleted).not.toHaveBeenCalled();
    // The card no longer says that all is set, and its own main button tries again.
    expect(tour()!.querySelector(".vx-tour__heading")?.textContent).toBe("One step left");
    expect([...tour()!.querySelectorAll(".vx-tour__actions button")].at(-1)?.textContent).toBe("Retry");

    await click(tourButton("Retry"));
    expect(tour()).toBeNull();
    expect(stub.saveConfig).toHaveBeenCalledTimes(2);
    expect(vi.mocked(stub.saveConfig).mock.calls[1][0].downloadSource).not.toBe(defaults.downloadSource);
    expect(stub.setTourCompleted).toHaveBeenCalledTimes(1);
  });

  it("can be left without the choices that could not be saved", async () => {
    const stub = installLauncher();
    vi.mocked(stub.saveConfig).mockRejectedValue({ code: "operation.busy", params: {} });
    await render(createElement(FirstRunTour));
    await chooseSecondSource();
    await click(tourButton("Start using Voxelight"));
    await click(tourButton("Continue without saving"));
    expect(tour()).toBeNull();
    expect(stub.saveConfig).toHaveBeenCalledTimes(1);
    expect(stub.setTourCompleted).toHaveBeenCalledTimes(1);
  });

  it("closes after a failed tour save for this session", async () => {
    const stub = installLauncher();
    vi.mocked(stub.setTourCompleted).mockRejectedValueOnce(new Error("save failed"));
    await render(createElement(FirstRunTour));

    await click(tourButton("Skip"));
    expect(tour()).toBeNull();
    expect(document.activeElement).toBe(main);
    expect(stub.setTourCompleted).toHaveBeenCalledTimes(1);
    expect(stub.saveConfig).not.toHaveBeenCalled();
  });

  it("closes the help dialog and moves focus into the reopened setup", async () => {
    installChromiumDialog();
    installLauncher({ tourCompleted: true });
    await render(createElement(ReopenHarness));
    expect(tour()).toBeNull();

    const launch = container.querySelector<HTMLButtonElement>("main button")!;
    const dialog = await openHelpFromKeyboard(launch);
    await click(showTourAgain(dialog));

    expect(tour()).not.toBeNull();
    expect(tour()?.textContent).toContain("Step 1 of 5");
    expect(dialog.hasAttribute("open")).toBe(false);
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 0));
    });
    expect(tour()?.contains(document.activeElement)).toBe(true);
  });

  it("keeps focus in the setup when reopened after skipping earlier in the session", async () => {
    installChromiumDialog();
    const stub = installLauncher();
    await render(createElement(ReopenHarness));
    expect(tour()).not.toBeNull();

    await click(tourButton("Skip"));
    expect(tour()).toBeNull();
    expect(stub.setTourCompleted).toHaveBeenCalledWith(true);

    const launch = container.querySelector<HTMLButtonElement>("main button")!;
    const dialog = await openHelpFromKeyboard(launch);
    await click(showTourAgain(dialog));

    expect(tour()).not.toBeNull();
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 0));
    });
    expect(tour()?.contains(document.activeElement)).toBe(true);
    expect(document.activeElement).not.toBe(launch);
  });

  it("gives the focus back to a drawer that was open under the setup", async () => {
    installLauncher();
    const drawer = document.createElement("section");
    drawer.setAttribute("role", "dialog");
    drawer.setAttribute("aria-modal", "true");
    drawer.tabIndex = -1;
    const body = document.createElement("div");
    body.className = "vx-app-body";
    body.append(drawer);
    document.body.append(body);
    try {
      await render(createElement(ReopenHarness));
      await click(tourButton("Skip"));
      expect(document.activeElement).toBe(drawer);
    } finally {
      body.remove();
    }
  });

  it("names the five destinations and three bar layers without separator dots in every locale", async () => {
    for (const locale of ["en-US", "zh-CN", "zh-TW", "ja-JP", "ko-KR", "ru-RU", "es-ES"] as const) {
      const local = createLauncherI18n(locale, locale);
      await local.initPromise;
      for (const step of ["home", "library", "discover", "multiplayer", "settings"] as const) {
        expect(local.t(`navigation.${step}`), `${locale} ${step}`).not.toBe("");
        expect(local.t(`shell:tour.steps.${step}.body`), `${locale} ${step} body`).not.toBe("");
        expect(local.t(`shell:tour.steps.${step}.body`), `${locale} ${step} body`).not.toContain("·");
        expect(local.exists(`shell:tour.steps.${step}.title`), `${locale} ${step} title`).toBe(false);
      }
      for (const item of ["search", "downloads", "accounts"] as const) {
        expect(local.t(`shell:tour.steps.${item}.body`), `${locale} ${item} body`).not.toBe("");
        expect(local.t(`shell:tour.steps.${item}.body`), `${locale} ${item} body`).not.toContain("·");
      }
      for (const key of ["shell:tour.destinations", "shell:tour.barLayers"] as const) {
        expect(local.t(key), `${locale} ${key}`).not.toBe("");
        expect(local.t(key), `${locale} ${key}`).not.toContain("·");
      }
    }
  });

  it("describes Lumen naturally in all seven locales without separator dots", async () => {
    const english = createLauncherI18n("en-US", "en-US");
    await english.initPromise;
    const keys = ["title", "body", "ownKey", "readOnly", "asksFirst", "setUp"] as const;
    for (const locale of ["en-US", "zh-CN", "zh-TW", "ja-JP", "ko-KR", "ru-RU", "es-ES"] as const) {
      const local = createLauncherI18n(locale, locale);
      await local.initPromise;
      for (const key of keys) {
        const text = local.t(`shell:tour.oobe.lumen.${key}`);
        expect(text.trim(), `${locale} lumen.${key}`).not.toBe("");
        expect(text, `${locale} lumen.${key}`).not.toContain("·");
        if (locale !== "en-US") {
          expect(text, `${locale} lumen.${key} must be translated`).not.toBe(english.t(`shell:tour.oobe.lumen.${key}`));
        }
      }
    }
  });

  it("shows the replay entrance button only when the full lattice intro is available and dispatches replay on activation", async () => {
    installLauncher();
    const replayed = vi.fn();
    window.addEventListener(WORLD_INTRO_REPLAY_EVENT, replayed);
    try {
      // Hidden under reduced motion / static tier by default in this suite.
      await render(createElement(FirstRunTour));
      expect(tour()?.querySelector("[data-world-intro-replay]")).toBeNull();

      // Shown when Full + Lattice + animated + available.
      state.appearance = { effects: "full", accentColor: "#0078d4", resolvedTheme: "dark", reducedMotion: false, highContrast: false };
      state.motionTier = { tier: "full", sceneStatic: false };
      await act(async () => publishWorldAvailability("available"));
      await render(createElement(FirstRunTour));
      const button = tour()?.querySelector<HTMLButtonElement>("[data-world-intro-replay]");
      expect(button).not.toBeNull();
      expect(button?.type).toBe("button");
      expect(button?.getAttribute("aria-label")).toBe("Replay entrance animation");
      expect(button?.textContent?.trim()).toBe("Replay entrance animation");

      await click(button!);
      expect(replayed).toHaveBeenCalledTimes(1);

      // Hidden when switching material to Solid, restored on Lattice.
      await click(tourButton("Solid"));
      expect(tour()?.querySelector("[data-world-intro-replay]")).toBeNull();
      await click(tourButton("Lattice"));
      expect(tour()?.querySelector("[data-world-intro-replay]")).not.toBeNull();

      // Hidden when switching effects to Lite, restored on Full.
      await click(tourButton("Lite (essential motion)"));
      expect(tour()?.querySelector("[data-world-intro-replay]")).toBeNull();
      await click(tourButton("Full (all effects)"));
      expect(tour()?.querySelector("[data-world-intro-replay]")).not.toBeNull();

      // Hidden when hardware or fallback tier cannot play the lattice intro.
      for (const unavailable of ["solid-only", "css", "lite"] as const) {
        await act(async () => publishWorldAvailability(unavailable));
        expect(tour()?.querySelector("[data-world-intro-replay]"), unavailable).toBeNull();
      }
      await act(async () => publishWorldAvailability("available"));
      expect(tour()?.querySelector("[data-world-intro-replay]")).not.toBeNull();

      // Hidden in high contrast or on non-appearance steps.
      state.appearance = { ...state.appearance, highContrast: true };
      await render(createElement(FirstRunTour));
      expect(tour()?.querySelector("[data-world-intro-replay]")).toBeNull();
      state.appearance = { ...state.appearance, highContrast: false };
      await render(createElement(FirstRunTour));
      expect(tour()?.querySelector("[data-world-intro-replay]")).not.toBeNull();
      await click(tourButton("Next"));
      expect(tour()?.querySelector("[data-world-intro-replay]")).toBeNull();
    } finally {
      window.removeEventListener(WORLD_INTRO_REPLAY_EVENT, replayed);
    }
  });

  it("localizes the replay entrance label naturally without middle dots in all seven locales", async () => {
    for (const locale of ["en-US", "zh-CN", "zh-TW", "ja-JP", "ko-KR", "ru-RU", "es-ES"] as const) {
      const local = createLauncherI18n(locale, locale);
      await local.initPromise;
      const label = local.t("settings:worldPreview.replayIntro");
      expect(label.trim().length, locale).toBeGreaterThan(0);
      expect(label, locale).not.toContain("·");
      if (locale === "zh-CN") expect(label).toBe("重播入场动画");
    }
  });
});
