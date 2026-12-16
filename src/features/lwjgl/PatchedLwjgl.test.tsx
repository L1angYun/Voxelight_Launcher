// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Config, type PatchedLwjglInfo, type RunningGame } from "../../lib/launcher";
import { PatchedLwjglLearnMore, PatchedLwjglProvider, usePatchedLwjgl, type PatchedLwjglContextValue } from "./PatchedLwjgl";

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
}));
const launcher = vi.hoisted(() => ({
  bootstrapped: true,
  config: {} as Config,
  data: { config: {} as Config, instances: [{ id: "fixture-world", name: "Pack starts" }] },
  running: [] as RunningGame[],
  markPatchedLwjglNoticeShown: vi.fn(),
}));
vi.mock("../../app/controller/LauncherProvider", () => ({ useLauncher: () => launcher }));

const commandMock = vi.mocked(command);
const info: PatchedLwjglInfo = {
  dataFolder: "C:\\Fixture\\Voxelight\\patched-lwjgl",
  sourceUrl: "https://github.com/L1angYun/Voxelight_Launcher/tree/main/third-party/lwjgl",
  versions: [
    { version: "3.2.2", minecraft: ["1.14.3", "1.15", "1.18.2"], originalSha256: "a".repeat(64), patchedSha256: "026011e7".padEnd(64, "0") },
    { version: "3.3.3", minecraft: ["1.20.5", "1.21", "1.21.11"], originalSha256: "b".repeat(64), patchedSha256: "c6e89cb7".padEnd(64, "1") },
    { version: "3.9.9", minecraft: ["26.0"], originalSha256: "c".repeat(64), patchedSha256: "d".repeat(64) },
  ],
};
const patchedGame: RunningGame = {
  gameId: "lwjgl-game", pid: 7, versionId: "1.21.1", instanceId: "fixture-world",
  patchedLwjgl: { version: "3.3.3", sha256: "c6e89cb7" },
};

let i18n: ReturnType<typeof createLauncherI18n>;
let root: Root;
let container: HTMLDivElement;
let context: PatchedLwjglContextValue;

function Probe() {
  context = usePatchedLwjgl();
  return <PatchedLwjglLearnMore />;
}

async function render() {
  await act(async () => {
    root.render(<I18nextProvider i18n={i18n}><PatchedLwjglProvider><Probe /></PatchedLwjglProvider></I18nextProvider>);
  });
}

const dialog = () => document.querySelector<HTMLDialogElement>("dialog[open]");

beforeAll(async () => {
  i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
});

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value: function (this: HTMLDialogElement) { this.open = true; } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value: function (this: HTMLDialogElement) { this.open = false; this.dispatchEvent(new Event("close")); } });
  launcher.config = { ...defaults };
  launcher.data.config = { ...defaults };
  launcher.running = [];
  launcher.markPatchedLwjglNoticeShown.mockReset();
  launcher.markPatchedLwjglNoticeShown.mockResolvedValue({ ...defaults, patchedLwjglNoticeShown: true });
  commandMock.mockReset();
  commandMock.mockImplementation(async (name) => name === "get_patched_lwjgl_info" ? info : null);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("patched lwjgl.dll explanation", () => {
  it("explains the crash, the fix, the unofficial build, the versions, the files and turning it off", async () => {
    await render();
    const learnMore = container.querySelector<HTMLButtonElement>(".vx-learn-more")!;
    expect(learnMore.textContent).toBe("Learn more");
    expect(learnMore.getAttribute("aria-haspopup")).toBe("dialog");
    await act(async () => learnMore.click());
    const text = dialog()!.textContent!;
    expect(dialog()!.querySelector("h2")?.textContent).toBe("Voxelight's patched lwjgl.dll");
    expect(text).toContain("LWJGL fixed this in 3.3.5");
    expect(text).toContain("The game itself is not modified");
    expect(text).toContain("not made by LWJGL or Mojang");
    expect(text).toContain("report it to Voxelight");
    // Versions, ranges and hashes come from the launcher, not from the text.
    const rows = [...dialog()!.querySelectorAll(".vx-lwjgl-dialog__versions > div")].map(row => row.textContent);
    expect(rows).toEqual([
      `LWJGL 3.2.2Minecraft 1.14.3 to 1.18.2${"026011e7".padEnd(64, "0")}`,
      `LWJGL 3.3.3Minecraft 1.20.5 to 1.21.11${"c6e89cb7".padEnd(64, "1")}`,
      `LWJGL 3.9.9Minecraft 26.0${"d".repeat(64)}`,
    ]);
    expect(text).toContain(info.dataFolder);
    const source = dialog()!.querySelector<HTMLAnchorElement>("a")!;
    expect(source.getAttribute("href")).toBe(info.sourceUrl);
    expect(source.textContent).toBe("Source code and build notes on GitHub");
    expect(text).toContain("BSD 3-Clause");
    expect(text).toContain("Turn off “Use the patched LWJGL core library” in Settings → Java; this applies to every instance.");
    expect(text).toContain("the launcher still restarts the game once by itself");
    expect(commandMock).toHaveBeenCalledTimes(1);

    // Read once: opening it again uses what the launcher said.
    await act(async () => [...dialog()!.querySelectorAll("button")].find(button => button.textContent === "Close")!.click());
    expect(dialog()).toBeNull();
    await act(async () => learnMore.click());
    expect(dialog()).not.toBeNull();
    expect(commandMock).toHaveBeenCalledTimes(1);
  });

  it("says when the version list cannot be read and reads it again on Retry", async () => {
    commandMock.mockRejectedValueOnce({ code: "internal.unexpected", params: {} });
    await render();
    await act(async () => container.querySelector<HTMLButtonElement>(".vx-learn-more")!.click());
    const alert = dialog()!.querySelector("[role=alert]")!;
    expect(alert.textContent).toContain("The version list could not be read.");
    await act(async () => alert.querySelector("button")!.click());
    expect(dialog()!.querySelector("[role=alert]")).toBeNull();
    expect(dialog()!.querySelectorAll(".vx-lwjgl-dialog__versions > div")).toHaveLength(3);
  });
});

describe("patched lwjgl.dll first-use note", () => {
  it("claims the first patched start, records it once where it shows, and ends with the game", async () => {
    await render();
    expect(context.firstUse).toBeNull();
    launcher.running = [{ gameId: "plain", pid: 1, versionId: "1.12.2" }, patchedGame];
    await render();
    expect(context.firstUse).toEqual({ gameId: "lwjgl-game", instanceId: "fixture-world", name: "Pack starts", version: "3.3.3", sha256: "c6e89cb7" });
    expect(launcher.markPatchedLwjglNoticeShown).not.toHaveBeenCalled();

    await act(async () => context.markShown("page"));
    await act(async () => context.markShown("toast"));
    expect(context.firstUse?.shown).toBe("page");
    expect(launcher.markPatchedLwjglNoticeShown).toHaveBeenCalledTimes(1);

    launcher.running = [];
    await render();
    expect(context.firstUse).toBeNull();
    // A later patched start in this session is not announced again.
    launcher.running = [{ ...patchedGame, gameId: "second" }];
    await render();
    expect(context.firstUse).toBeNull();
  });

  it("stays silent once the note was recorded, and for starts without the patched file", async () => {
    launcher.running = [{ ...patchedGame, patchedLwjgl: undefined }];
    await render();
    expect(context.firstUse).toBeNull();
    launcher.config = { ...defaults, patchedLwjglNoticeShown: true };
    launcher.running = [patchedGame];
    await render();
    expect(context.firstUse).toBeNull();
  });
});
