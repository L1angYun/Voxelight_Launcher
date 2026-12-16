// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../i18n";
import { ToastProvider } from "../components/ui/ToastProvider";
import type { LauncherNotice } from "./controller/types";
import type { NavigationPage } from "./FloatingNav";

const launcher = vi.hoisted(() => ({
  notice: null as LauncherNotice | null,
  dismissNotice: vi.fn(),
  refresh: vi.fn(async () => true),
}));

vi.mock("./controller/LauncherProvider", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./controller/LauncherProvider")>()),
  useLauncher: () => launcher,
}));
vi.mock("./AppearanceProvider", async (importOriginal) => {
  const appearance = { effects: "full", reducedMotion: false, reducedTransparency: false, highContrast: false, resolvedTheme: "dark" };
  return {
    ...(await importOriginal<typeof import("./AppearanceProvider")>()),
    useAppearance: () => appearance,
    useOptionalAppearance: () => appearance,
  };
});
vi.mock("../components/WorldScene", () => ({ WorldScene: () => null }));
vi.mock("../visual/character/CharacterCanvas", () => ({ CharacterCanvas: () => null }));

let i18n: ReturnType<typeof createLauncherI18n>;
let root: Root;
let container: HTMLDivElement;

const crash = (instanceId: string): LauncherNotice => ({
  kind: "error",
  code: "game.crashed",
  params: { name: "Pack starts", instanceId, code: -1073741819, requestedStop: false },
});

async function show(page: NavigationPage, homeInstanceId = "fixture-world") {
  const { LauncherNoticeBridge } = await import("./App");
  await act(async () => {
    root.render(
      <I18nextProvider i18n={i18n}>
        <ToastProvider>
          <LauncherNoticeBridge introActive={false} page={page} homeInstanceId={homeInstanceId} />
        </ToastProvider>
      </I18nextProvider>,
    );
  });
}

/** The notification on screen now; one playing its exit no longer counts. */
const toast = () => document.querySelector<HTMLElement>(".vx-toast[data-present='true']");

beforeAll(async () => {
  i18n = createLauncherI18n("zh-CN", "zh-CN");
  await i18n.initPromise;
  // The first import of App pulls in the whole page tree; pay for it here, not in the first test.
  await import("./App");
}, 30_000);

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  launcher.notice = null;
  launcher.dismissNotice.mockReset();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("crash notices beside Home's crash card", () => {
  it("raises no toast on Home for a crash of the instance Home shows", async () => {
    launcher.notice = crash("fixture-world");
    await show("home");
    expect(toast()).toBeNull();
    // The notice stays: Home's card is built from it.
    expect(launcher.dismissNotice).not.toHaveBeenCalled();
  });

  it("keeps the toast on every other page, where it is the only sign of the crash", async () => {
    launcher.notice = crash("fixture-world");
    await show("library");
    expect(toast()?.textContent).toContain("Pack starts 异常退出（退出码 -1073741819）");
  });

  it("keeps the named toast on Home when another instance crashed", async () => {
    launcher.notice = crash("fixture-other");
    await show("home");
    expect(toast()?.textContent).toContain("Pack starts 异常退出");
  });

  it("withdraws a crash toast once the player reaches Home and never raises it again after leaving", async () => {
    launcher.notice = crash("fixture-world");
    await show("library");
    expect(toast()).not.toBeNull();
    await show("home");
    expect(toast()).toBeNull();
    expect(launcher.dismissNotice).not.toHaveBeenCalled();
    await show("library");
    expect(toast()).toBeNull();
    await show("settings");
    expect(toast()).toBeNull();
    expect(launcher.dismissNotice).not.toHaveBeenCalled();
  });

  it("clears an earlier notice's toast without taking the crash away from Home's card", async () => {
    launcher.notice = { kind: "error", code: "refresh.failed" };
    await show("home");
    expect(toast()).not.toBeNull();
    launcher.notice = crash("fixture-world");
    await show("home");
    expect(toast()).toBeNull();
    expect(launcher.dismissNotice).not.toHaveBeenCalled();
  });

  it("still ends the notice when the player closes its toast elsewhere", async () => {
    launcher.notice = crash("fixture-world");
    await show("library");
    await act(async () => toast()!.querySelector<HTMLButtonElement>("button:last-of-type")!.click());
    expect(launcher.dismissNotice).toHaveBeenCalledTimes(1);
  });
});
