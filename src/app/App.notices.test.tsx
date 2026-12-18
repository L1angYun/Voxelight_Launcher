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
import { command, type RunningGame } from "../lib/launcher";
import { LauncherError } from "../lib/errors";
import { LeaveGuardProvider } from "./leaveGuard";
import { LauncherUpdateProvider } from "../features/updates/LauncherUpdates";

const launcher = vi.hoisted(() => ({
  notice: null as LauncherNotice | null,
  dismissNotice: vi.fn(),
  refresh: vi.fn(async () => true),
  bootstrapped: true,
  config: { patchedLwjglNoticeShown: false },
  data: { config: { patchedLwjglNoticeShown: false, checkForUpdates: false }, capabilities: {}, instances: [{ id: "fixture-world", name: "合成测试世界" }] },
  running: [] as RunningGame[],
  markPatchedLwjglNoticeShown: vi.fn(async () => ({})),
}));

vi.mock("../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/launcher")>()),
  desktop: true,
  command: vi.fn(),
  events: async () => () => {},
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
          <LeaveGuardProvider>
            <LauncherUpdateProvider>
              <LauncherNoticeBridge introActive={false} page={page} homeInstanceId={homeInstanceId} />
            </LauncherUpdateProvider>
          </LeaveGuardProvider>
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
  launcher.data.config.checkForUpdates = false;
  vi.mocked(command).mockReset();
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

  async function showCrashWithPendingUpdate() {
    launcher.data.config.checkForUpdates = true;
    vi.mocked(command).mockResolvedValueOnce({ download: "idle", check: null })
      .mockResolvedValueOnce({ status: "newer", latestVersion: "0.7.1", installerSize: null });
    launcher.notice = crash("fixture-world");
    await show("home");
    expect(command).toHaveBeenCalledWith("check_launcher_update");
    expect(toast()).toBeNull();
  }

  it("offers the pending startup update after leaving Home without replaying or clearing the crash", async () => {
    await showCrashWithPendingUpdate();
    await show("library");
    expect(toast()?.textContent).toContain("0.7.1");
    expect(launcher.dismissNotice).not.toHaveBeenCalled();
  });

  it("holds the startup update for a new crash on leaving Home", async () => {
    await showCrashWithPendingUpdate();
    launcher.notice = crash("fixture-world");
    await show("library");
    expect(toast()?.textContent).toContain("Pack starts");
    launcher.notice = null;
    await show("library");
    expect(toast()?.textContent).toContain("0.7.1");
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

  it("shows a failed loader installer notice with the translated exit code message", async () => {
    launcher.notice = {
      kind: "error",
      code: "loader.installerFailed",
      params: { loader: "Forge", code: 1 },
      error: new LauncherError("loader.installerFailed", { loader: "Forge", code: 1 }),
    };
    await show("library");
    expect(toast()?.textContent).toContain(
      "Forge 官方安装程序没有完成，退出码 1。最常见的原因是下载中途断开。请在下载页重试这个任务；如果一直失败，请检查网络连接和代理设置。",
    );
  });
});

describe("patched lwjgl.dll notices", () => {
  const patchedGame: RunningGame = {
    gameId: "lwjgl-game", pid: 7, versionId: "1.21.1", instanceId: "fixture-world",
    patchedLwjgl: { version: "3.3.3", sha256: "c6e89cb7" },
  };
  const launched: LauncherNotice = { kind: "success", code: "game.launchedNamed", params: { name: "合成测试世界", gameId: patchedGame.gameId } };
  const failed = (persisted: boolean, name?: string): LauncherNotice => ({
    kind: "error",
    code: name ? "game.crashed" : "game.exited",
    params: { ...(name ? { name } : {}), instanceId: "fixture-world", code: 1, requestedStop: false, patchedLwjgl: { version: "3.3.3", sha256: "c6e89cb7", persisted } },
  });

  async function showWithNote(page: NavigationPage, homeInstanceId = "fixture-world") {
    const { LauncherNoticeBridge } = await import("./App");
    const { PatchedLwjglProvider } = await import("../features/lwjgl/PatchedLwjgl");
    const { PatchedLwjglNoticeBridge } = await import("../features/lwjgl/PatchedLwjglNoticeBridge");
    await act(async () => {
      root.render(
        <I18nextProvider i18n={i18n}>
          <ToastProvider>
            <LeaveGuardProvider>
              <PatchedLwjglProvider>
                <LauncherNoticeBridge introActive={false} page={page} homeInstanceId={homeInstanceId} />
                <PatchedLwjglNoticeBridge introActive={false} page={page} homeInstanceId={homeInstanceId} />
              </PatchedLwjglProvider>
            </LeaveGuardProvider>
          </ToastProvider>
        </I18nextProvider>,
      );
    });
  }

  beforeEach(() => {
    launcher.running = [];
    launcher.config = { patchedLwjglNoticeShown: false };
    launcher.markPatchedLwjglNoticeShown.mockClear();
  });

  it("says once that a start used the patched file, in place of the launch toast that came after it", async () => {
    launcher.running = [patchedGame];
    await showWithNote("library");
    expect(toast()?.textContent).toContain("合成测试世界 已启动。这次启动使用了 Voxelight 修补的 lwjgl.dll，用来避免启动崩溃。");
    expect(toast()?.querySelector("button")?.textContent).toBe("了解详情");
    expect(launcher.markPatchedLwjglNoticeShown).toHaveBeenCalledTimes(1);

    launcher.notice = launched;
    await showWithNote("library");
    expect(toast()?.textContent).toContain("这次启动使用了 Voxelight 修补的 lwjgl.dll");
    expect(launcher.dismissNotice).toHaveBeenCalledTimes(1);
  });

  it("keeps a different game's launch notification while the first-use toast is present", async () => {
    launcher.running = [patchedGame];
    await showWithNote("library");
    launcher.notice = { ...launched, params: { name: "Other pack", gameId: "other" } };
    await showWithNote("library");
    expect(document.body.textContent).toContain("Other pack 已启动");
    expect(launcher.dismissNotice).not.toHaveBeenCalled();
  });

  it("replaces a launch toast that came first with the note", async () => {
    launcher.notice = launched;
    await showWithNote("library");
    expect(toast()?.textContent).toContain("合成测试世界 已启动");
    expect(toast()?.textContent).not.toContain("lwjgl.dll");
    launcher.running = [patchedGame];
    await showWithNote("library");
    expect(toast()?.textContent).toContain("这次启动使用了 Voxelight 修补的 lwjgl.dll");
  });

  it("shows a separate first-use toast when a crash occupies the Home card", async () => {
    launcher.notice = crash("fixture-world");
    launcher.running = [patchedGame];
    await showWithNote("home");
    expect(toast()?.textContent).toContain("这次启动使用了 Voxelight 修补的 lwjgl.dll");
    expect(launcher.markPatchedLwjglNoticeShown).toHaveBeenCalledTimes(1);
    expect(launcher.dismissNotice).not.toHaveBeenCalled();
  });

  it("leaves the note to Home's card for the instance in the dock, and records it there", async () => {
    launcher.running = [patchedGame];
    await showWithNote("home");
    expect(toast()).toBeNull();
    expect(launcher.markPatchedLwjglNoticeShown).toHaveBeenCalledTimes(1);
    // Shown once: another page or instance later raises no toast for it.
    await showWithNote("library");
    expect(toast()).toBeNull();
  });

  it("raises the toast when the start ends after the player has left Home", async () => {
    await showWithNote("home");
    launcher.running = [patchedGame];
    await showWithNote("library");
    expect(toast()?.textContent).toContain("这次启动使用了 Voxelight 修补的 lwjgl.dll");
    await showWithNote("home");
    expect(launcher.markPatchedLwjglNoticeShown).toHaveBeenCalledTimes(1);
  });

  it("explains a failed load before the generic crash text, keeping the exit code", async () => {
    launcher.notice = failed(true, "Pack starts");
    await showWithNote("library");
    expect(toast()?.textContent).toContain("Pack starts 异常退出（退出码 1）。Voxelight 修补的 lwjgl.dll 似乎没能加载，之后启动这个实例会改用原版文件。");
    expect([...toast()!.querySelectorAll("button")].map(button => button.textContent)).toContain("了解详情");

    launcher.notice = failed(false, "Pack starts");
    await showWithNote("library");
    expect(toast()?.textContent).toContain("Voxelight 修补的 lwjgl.dll 似乎没能加载；如果再次发生，可以在“设置 → Java”中关闭它。");
    expect(toast()?.textContent).not.toContain("改用原版文件");

    launcher.notice = failed(true);
    await showWithNote("library");
    expect(toast()?.textContent).toContain("游戏异常退出（退出码 1）。Voxelight 修补的 lwjgl.dll 似乎没能加载");
  });
});
