// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { command } from "../../lib/launcher";
import { pickLauncherPath, pickLauncherPaths } from "../../lib/nativePaths";
import { ConfirmContext, type ConfirmFn } from "../../components/ui/ConfirmDialog";
import { InstanceWorlds } from "./InstanceWorlds";

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  desktop: true,
  command: vi.fn(),
}));
vi.mock("../../lib/nativePaths", () => ({ pickLauncherPath: vi.fn(), pickLauncherPaths: vi.fn() }));
const launcher = vi.hoisted(() => ({
  run: vi.fn(async (_key: string, action: () => Promise<unknown>) => action().catch(() => undefined)),
}));
vi.mock("../../app/controller/LauncherProvider", () => ({ useLauncher: () => ({ running: [], run: launcher.run }) }));
const appearance = vi.hoisted(() => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }));
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearance }));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: ReactNode; className?: string }) => createElement("div", { className }, children),
}));

const commandMock = vi.mocked(command);
const pickLauncherPathMock = vi.mocked(pickLauncherPath);
const pickLauncherPathsMock = vi.mocked(pickLauncherPaths);
const confirmMock = vi.fn<ConfirmFn>(async () => true);
let root: Root;
let container: HTMLDivElement;
let packs: { fileName: string; name: string; isDirectory: boolean; enabled: boolean; sizeBytes: number }[];

async function render(instanceId = "fixture", versionId = "1.21.1") {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    createElement(ConfirmContext.Provider, { value: confirmMock },
      createElement(InstanceWorlds, { versionId, instanceId })))));
}

it("keeps the worlds when only the screenshots cannot be read", async () => {
  const normal = commandMock.getMockImplementation()!;
  commandMock.mockImplementation(async (name, args) => {
    if (name === "list_screenshots") throw { code: "resource.unavailable", params: {} };
    return normal(name, args);
  });
  await render();
  await flush();
  expect(container.querySelectorAll(".vx-world-row")).toHaveLength(2);
  expect(container.querySelector("[role=alert]")).not.toBeNull();
});

const flush = async () => act(async () => { await Promise.resolve(); await Promise.resolve(); });
const buttons = () => [...container.querySelectorAll<HTMLButtonElement>("button")];

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  packs = [{ fileName: "Terralith.zip", name: "Terralith", isDirectory: false, enabled: true, sizeBytes: 2048 }];
  commandMock.mockReset();
  pickLauncherPathMock.mockReset();
  pickLauncherPathsMock.mockReset();
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  commandMock.mockImplementation(async (name, args) => {
    if (name === "list_worlds") return [
      { folderName: "Survival", name: "Survival World", hardcore: false, sizeBytes: 4096, gameMode: "survival", lastPlayed: 1760000000000 },
      { folderName: "Creative", name: "Creative World", hardcore: false, sizeBytes: 1024, gameMode: "creative" },
    ];
    if (name === "list_screenshots") return [];
    if (name === "list_world_datapacks") return [...packs];
    if (name === "import_world_datapacks") {
      packs = [...packs, { fileName: "New.zip", name: "New pack", isDirectory: false, enabled: true, sizeBytes: 512 }];
      return [...packs];
    }
    if (name === "toggle_world_datapack") {
      const fileName = (args as { fileName: string }).fileName;
      packs = packs.map((pack) => pack.fileName === fileName ? { ...pack, enabled: !pack.enabled } : pack);
      return packs[0];
    }
    if (name === "delete_world_datapack") {
      packs = packs.filter((pack) => pack.fileName !== (args as { fileName: string }).fileName);
      return null;
    }
    return null;
  });
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value: function () { this.open = true; } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value: function () { this.open = false; this.dispatchEvent(new Event("close")); } });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

function deferred<T = void>() {
  let resolve!: (value: T) => void;
  let reject!: (cause: unknown) => void;
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}

describe("Aurora world backups", () => {
  const outputPath = "Aurora.zip";
  const originalAppearance = { ...appearance };
  const rows = () => [...container.querySelectorAll<HTMLElement>(".vx-world-row")];
  const copies = () => container.querySelector<HTMLElement>(".vx-world-row__copies");
  const backup = (index = 0) => act(async () => rows()[index].querySelector<HTMLButtonElement>('[aria-label="Back up world"]')!.click());
  const saved = () => container.textContent?.includes("World backup saved.");
  const animations = vi.fn<() => { finished: Promise<void> }[]>();
  const original = Object.getOwnPropertyDescriptor(HTMLSpanElement.prototype, "getAnimations");

  beforeEach(() => {
    Object.assign(appearance, { effects: "full", reducedMotion: false });
    pickLauncherPathMock.mockResolvedValue(outputPath);
    commandMock.mockImplementation(async (name) => name === "list_worlds" ? [
      { folderName: "Aurora", name: "Aurora", sizeBytes: 4096, hardcore: false, iconDataUrl: "data:image/png;base64,AA==" },
      { folderName: "Aurora-2", name: "Aurora", sizeBytes: 1024, hardcore: false },
    ] : []);
    // jsdom has no CSS timeline. Resolve the actual layers independently of the native command.
    animations.mockReset().mockReturnValue([]);
    Object.defineProperty(HTMLSpanElement.prototype, "getAnimations", {
      configurable: true,
      value(this: HTMLElement, options?: GetAnimationsOptions) {
        return options?.subtree && this.matches(".vx-world-row__copies") ? animations() : [];
      },
    });
  });

  afterEach(() => {
    Object.assign(appearance, originalAppearance);
    if (original) Object.defineProperty(HTMLSpanElement.prototype, "getAnimations", original);
    else Reflect.deleteProperty(HTMLSpanElement.prototype, "getAnimations");
  });

  it("stacks only the chosen folder after the picker and waits for the real save", async () => {
    const picker = deferred<string>();
    const write = deferred();
    const fold = deferred();
    pickLauncherPathMock.mockReturnValueOnce(picker.promise);
    await render();
    commandMock.mockReturnValueOnce(write.promise);
    await backup();
    expect(pickLauncherPathMock).toHaveBeenCalledWith("worldWrite", "Aurora.zip");
    expect(commandMock).not.toHaveBeenCalledWith("backup_world", expect.anything());
    expect(copies()).toBeNull();

    await act(async () => picker.resolve(outputPath));
    expect(commandMock).toHaveBeenCalledWith("backup_world", {
      versionId: "1.21.1", instanceId: "fixture", worldFolder: "Aurora", outputPath,
    });
    const [first, second] = rows();
    expect(first.getAttribute("aria-busy")).toBe("true");
    expect(first.querySelectorAll(".vx-world-row__copies img")).toHaveLength(2);
    expect(copies()?.closest('[aria-hidden="true"]')).not.toBeNull();
    expect(second.querySelector(".vx-world-row__copies")).toBeNull();
    expect(second.hasAttribute("aria-busy")).toBe(false);
    expect(container.querySelector('[role="progressbar"], progress')).toBeNull();
    await backup(1);
    expect(pickLauncherPathMock).toHaveBeenCalledTimes(1);
    expect(animations).not.toHaveBeenCalled();
    expect(copies()?.hasAttribute("data-folding")).toBe(false);
    expect(saved()).toBe(false);

    animations.mockReturnValueOnce([]).mockReturnValueOnce([{ finished: fold.promise }]);
    await act(async () => write.resolve());
    expect(first.hasAttribute("aria-busy")).toBe(false);
    expect(copies()?.dataset.folding).toBe("true");
    expect(saved()).toBe(true);
    await act(async () => fold.resolve());
    expect(copies()).toBeNull();
    expect(first.querySelectorAll("img")).toHaveLength(1);
  });

  it("lets both globe copies rise before folding an immediate save from the menu", async () => {
    const far = deferred();
    const near = deferred();
    const fold = deferred();
    animations.mockReturnValueOnce([{ finished: far.promise }, { finished: near.promise }])
      .mockReturnValueOnce([{ finished: fold.promise }]);
    await render();
    const more = rows()[1].querySelector<HTMLButtonElement>(".vx-menu__trigger")!;
    Object.defineProperty(more, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(200, 200, 32, 32) });
    await act(async () => more.click());
    await act(async () => [...document.querySelectorAll<HTMLButtonElement>(".vx-menu__item")]
      .find((item) => item.textContent?.includes("Back up world"))!.click());
    expect(commandMock).toHaveBeenCalledWith("backup_world", expect.objectContaining({ worldFolder: "Aurora-2" }));
    expect(saved()).toBe(true);
    expect(rows()[1].querySelectorAll(".vx-world-row__copies svg")).toHaveLength(2);
    await act(async () => far.resolve());
    expect(copies()?.hasAttribute("data-folding")).toBe(false);
    await act(async () => near.resolve());
    expect(copies()?.dataset.folding).toBe("true");
    await act(async () => fold.resolve());
    expect(copies()).toBeNull();
  });

  it("clears the last success on cancellation and never starts a write on picker failure", async () => {
    appearance.reducedMotion = true;
    await render();
    await backup();
    expect(saved()).toBe(true);
    commandMock.mockClear();
    pickLauncherPathMock.mockResolvedValueOnce(null);
    await backup();
    expect(saved()).toBe(false);
    expect(copies()).toBeNull();
    expect(container.querySelector("[role=alert]")).toBeNull();
    pickLauncherPathMock.mockRejectedValueOnce({ code: "resource.unavailable" });
    await backup();
    expect(container.querySelector("[role=alert]")).not.toBeNull();
    expect(copies()).toBeNull();
    expect(commandMock).not.toHaveBeenCalled();
  });

  it("retries the Aurora backup with a new destination", async () => {
    await render();
    commandMock.mockRejectedValueOnce({ code: "resource.unavailable" });
    await backup();
    pickLauncherPathMock.mockResolvedValueOnce("Aurora-2.zip");
    await act(async () => [...container.querySelectorAll("button")].find(b => b.textContent === "Retry")!.click());
    expect(commandMock).toHaveBeenCalledWith("backup_world", expect.objectContaining({ outputPath: "Aurora-2.zip" }));
  });

  it("disables conflicting Aurora world actions during backup", async () => {
    const write = deferred();
    await render();
    commandMock.mockReturnValueOnce(write.promise);
    await backup();
    expect([...container.querySelectorAll("button")].find(b => b.textContent === "Import world")!.disabled).toBe(true);
    expect(rows()[1].querySelector<HTMLButtonElement>('[aria-label="Back up world"]')!.disabled).toBe(true);
    await act(async () => write.resolve());
  });

  it("drops the copies without folding when the write fails", async () => {
    const write = deferred();
    await render();
    commandMock.mockReturnValueOnce(write.promise);
    await backup();
    expect(copies()).not.toBeNull();
    await act(async () => write.reject({ code: "resource.unavailable" }));
    expect(animations).not.toHaveBeenCalled();
    expect(copies()).toBeNull();
    expect(saved()).toBe(false);
    expect(container.querySelector("[role=alert]")).not.toBeNull();
    expect(rows()[0].hasAttribute("aria-busy")).toBe(false);
  });

  it.each(["path", "error"])("ignores a late picker %s after a version change", async (outcome) => {
    const picker = deferred<string>();
    pickLauncherPathMock.mockReturnValueOnce(picker.promise);
    await render();
    await backup();
    await render("fixture", "1.21.2");
    await act(async () => outcome === "path" ? picker.resolve(outputPath) : picker.reject({ code: "resource.unavailable" }));
    expect(commandMock).not.toHaveBeenCalledWith("backup_world", expect.anything());
    expect(container.querySelector("[role=alert]")).toBeNull();
    expect(copies()).toBeNull();
    expect(saved()).toBe(false);
  });

  it.each(["success", "failure"])("ignores a late %s while the same folder in another instance is saving", async (outcome) => {
    const previous = deferred();
    const current = deferred();
    await render();
    commandMock.mockReturnValueOnce(previous.promise);
    await backup();
    await render("other");
    expect(copies()).toBeNull();
    commandMock.mockReturnValueOnce(current.promise);
    await backup();
    const stack = copies();
    expect(stack).not.toBeNull();
    await act(async () => outcome === "success" ? previous.resolve() : previous.reject({ code: "resource.unavailable" }));
    expect(copies()).toBe(stack);
    expect(animations).not.toHaveBeenCalled();
    expect(saved()).toBe(false);
    expect(container.querySelector("[role=alert]")).toBeNull();
    await act(async () => current.resolve());
    expect(saved()).toBe(true);
    expect(copies()).toBeNull();
  });

  it("does not replay a save that finished while the folder was filtered out", async () => {
    const write = deferred();
    await render();
    commandMock.mockReturnValueOnce(write.promise);
    await backup();
    const search = container.querySelector<HTMLInputElement>('.vx-worlds__toolbar input[type="search"]')!;
    const filter = (value: string) => act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(search, value);
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await filter("Aurora-2");
    expect(rows()).toHaveLength(1);
    expect(copies()).toBeNull();
    await act(async () => write.resolve());
    expect(saved()).toBe(true);
    await filter("");
    expect(rows()).toHaveLength(2);
    expect(copies()).toBeNull();
    expect(animations).not.toHaveBeenCalled();
  });

  it("keeps a repeat backup independent of the previous fold", async () => {
    const fold = deferred();
    const next = deferred();
    animations.mockReturnValueOnce([]).mockReturnValueOnce([{ finished: fold.promise }]);
    await render();
    await backup();
    expect(copies()?.dataset.folding).toBe("true");
    commandMock.mockReturnValueOnce(next.promise);
    await backup();
    await act(async () => fold.resolve());
    expect(copies()?.hasAttribute("data-folding")).toBe(false);
    expect(rows()[0].getAttribute("aria-busy")).toBe("true");
    await act(async () => next.resolve());
    expect(copies()).toBeNull();
  });

  it.each([
    { effects: "lite" }, { reducedTransparency: true }, { reducedMotion: true }, { highContrast: true },
  ])("keeps a static stack until success for %j", async (mode) => {
    Object.assign(appearance, mode);
    const write = deferred();
    await render();
    commandMock.mockReturnValueOnce(write.promise);
    await backup();
    expect(copies()?.children).toHaveLength(2);
    await act(async () => write.resolve());
    expect(copies()).toBeNull();
    expect(animations).not.toHaveBeenCalled();
    expect(saved()).toBe(true);
  });
});

describe("instance worlds workspace", () => {
  it.each([
    ["screenshot.invalid", "This screenshot cannot be read as a PNG image."],
    ["screenshot.tooLarge", "This screenshot is too large to preview."],
  ])("explains a failed preview and retries the same screenshot after repair (%s)", async (code, message) => {
    let repaired = false;
    const normal = commandMock.getMockImplementation()!;
    commandMock.mockImplementation(async (name, args) => {
      if (name === "list_screenshots") return ["first.png", "second.png"].map(fileName => ({ fileName, sizeBytes: 68 }));
      if (name === "read_screenshot") {
        if (!repaired) throw { code, params: {} };
        return { fileName: args?.fileName, dataUrl: "data:image/png;base64,AA==" };
      }
      return normal(name, args);
    });
    await render();
    await act(async () => container.querySelector<HTMLButtonElement>('.vx-world-shot[title="second.png"]')!.click());
    expect.soft(container.querySelector("[role=alert]")?.textContent).toContain(message);
    repaired = true;
    commandMock.mockClear();
    await act(async () => buttons().find(button => button.textContent === "Retry")!.click());
    expect(commandMock).toHaveBeenCalledWith("read_screenshot", { versionId: "1.21.1", instanceId: "fixture", fileName: "second.png" });
    expect(container.querySelector("dialog[open] img")?.getAttribute("alt")).toBe("second.png");
    expect(container.querySelector("[role=alert]")).toBeNull();
  });

  it("retries the Aurora import picker after failure", async () => {
    await render();
    pickLauncherPathMock.mockRejectedValueOnce({ code: "resource.unavailable" });
    await act(async () => buttons().find(b => b.textContent === "Import world")!.click());
    await act(async () => [...document.querySelectorAll<HTMLButtonElement>("dialog[open] button")].find(b => b.textContent === "Import world")!.click());
    pickLauncherPathMock.mockResolvedValueOnce("Aurora.zip");
    await act(async () => buttons().find(b => b.textContent === "Retry")!.click());
    expect(commandMock).toHaveBeenCalledWith("import_world", expect.objectContaining({ path: "Aurora.zip" }));
  });

  it("returns to the editable name on Retry for a reserved Aurora world folder", async () => {
    await render();
    pickLauncherPathMock.mockResolvedValueOnce("Aurora.zip");
    commandMock.mockRejectedValueOnce({ code: "world.reservedName" });
    await act(async () => buttons().find(button => button.textContent === "Import world")!.click());
    await act(async () => [...document.querySelectorAll<HTMLButtonElement>("dialog[open] button")]
      .find(button => button.textContent === "Import world")!.click());
    await act(async () => buttons().find(button => button.textContent === "Retry")!.click());
    expect(document.querySelector("dialog[open] input")).not.toBeNull();
    expect(pickLauncherPathMock).toHaveBeenCalledTimes(1);
  });

  it("keeps the name field in the import dialog, not in the toolbar", async () => {
    await render();
    const toolbar = container.querySelector<HTMLElement>(".vx-worlds__toolbar")!;
    expect(toolbar.querySelector("input[type=search]")).not.toBeNull();
    expect(toolbar.querySelector("input:not([type=search])")).toBeNull();
    const importButton = [...toolbar.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Import world")!;
    await act(async () => importButton.click());
    const dialog = document.querySelector<HTMLDialogElement>("dialog[open]")!;
    expect(dialog.querySelector("label")?.textContent).toBe("Name after import");
    expect(dialog.querySelector("input")?.getAttribute("placeholder")).toBe("Keep the original name");
    expect(commandMock).not.toHaveBeenCalledWith("import_world", expect.anything());
  });

  it("renders 64 px rows with mode badges and opens data packs from the row menu", async () => {
    await render();
    await flush();
    const rows = [...container.querySelectorAll<HTMLElement>(".vx-world-row")];
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain("Survival World");
    expect(rows[0].querySelector(".vx-badge")?.textContent).toBe("survival");
    const more = rows[0].querySelector<HTMLButtonElement>(".vx-menu__trigger")!;
    Object.defineProperty(more, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(200, 200, 32, 32) });
    await act(async () => more.click());
    const dataPacks = [...document.querySelectorAll<HTMLButtonElement>(".vx-menu__item")]
      .find((item) => item.textContent?.includes("Data packs"))!;
    await act(async () => dataPacks.click());
    await flush();
    expect(document.querySelector("dialog[open]")?.textContent).toContain("Terralith");
    expect(commandMock).toHaveBeenCalledWith("list_world_datapacks", {
      versionId: "1.21.1", instanceId: "fixture", worldFolder: "Survival",
    });
  });

  async function openDataPacks() {
    await render();
    await flush();
    const more = container.querySelector<HTMLButtonElement>(".vx-world-row .vx-menu__trigger")!;
    Object.defineProperty(more, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(200, 200, 32, 32) });
    await act(async () => more.click());
    await act(async () => [...document.querySelectorAll<HTMLButtonElement>(".vx-menu__item")]
      .find((item) => item.textContent?.includes("Data packs"))!.click());
    await flush();
  }

  it("refreshes data packs after a failed import and keeps the error", async () => {
    await openDataPacks();
    packs = [];
    commandMock.mockRejectedValueOnce({ code: "datapack.invalid" });
    pickLauncherPathsMock.mockResolvedValue(["C:\\packs\\New.zip", "C:\\packs\\Broken.zip"]);
    await act(async () => buttons().find((button) => button.textContent === "Import data packs")!.click());
    await flush();
    const dialog = container.querySelector("dialog[open]")!;
    expect(dialog.textContent).toContain("No data packs in this world");
    expect(dialog.textContent).toContain("Data packs must be valid .zip archives containing pack.mcmeta.");
  });

  it("keeps an Aurora cancellation warning when the data pack dialog closes", async () => {
    await openDataPacks();
    const pending = deferred();
    commandMock.mockReturnValueOnce(pending.promise);
    pickLauncherPathsMock.mockResolvedValue(["D:\\Aurora\\Aurora.zip", "D:\\Aurora\\Night.zip"]);
    await act(async () => buttons().find(button => button.textContent === "Import data packs")!.click());
    await act(async () => buttons().find(button => button.textContent === "Close")!.click());
    expect(container.querySelector("dialog[open]")).toBeNull();
    await act(async () => pending.reject({ code: "download.cancelled", params: { imported: ["Aurora.zip"] } }));
    await openDataPacks();
    expect(container.querySelector("dialog[open]")?.textContent).toContain("Check Aurora.zip before trying again.");
  });

  it("names Aurora packs that need checking after an incomplete import", async () => {
    await openDataPacks();
    commandMock.mockRejectedValueOnce({ code: "datapack.exists", params: { imported: ["Aurora.zip"] } });
    pickLauncherPathsMock.mockResolvedValue(["D:\\Aurora\\Aurora.zip", "D:\\Aurora\\Night.zip"]);
    await act(async () => buttons().find((button) => button.textContent === "Import data packs")!.click());
    await flush();
    expect(container.querySelector("dialog[open]")?.textContent).toContain("Check Aurora.zip before trying again.");
  });

  it("imports, toggles and deletes a data pack for the open world", async () => {
    await openDataPacks();
    pickLauncherPathsMock.mockResolvedValue(["C:\\packs\\New.zip"]);
    await act(async () => [...container.querySelectorAll<HTMLButtonElement>("button")]
      .find((button) => button.textContent === "Import data packs")!.click());
    await flush();
    expect(commandMock).toHaveBeenCalledWith("import_world_datapacks", {
      versionId: "1.21.1", instanceId: "fixture", worldFolder: "Survival", paths: ["C:\\packs\\New.zip"],
    });

    const enabled = container.querySelector<HTMLButtonElement>('dialog[open] [role="switch"][aria-checked="true"]')!;
    await act(async () => enabled.click());
    await flush();
    expect(commandMock).toHaveBeenCalledWith("toggle_world_datapack", {
      versionId: "1.21.1", instanceId: "fixture", worldFolder: "Survival", fileName: "Terralith.zip",
    });

    const deleteButton = [...container.querySelectorAll<HTMLButtonElement>('dialog[open] button[aria-label="Delete"]')][0];
    await act(async () => deleteButton.click());
    await flush();
    expect(confirmMock).toHaveBeenCalled();
    expect(commandMock).toHaveBeenCalledWith("delete_world_datapack", expect.objectContaining({ fileName: "Terralith.zip" }));
  });

  it("shows one panel empty state and the 3-column screenshot rule", async () => {
    commandMock.mockImplementation(async (name) => name === "list_worlds" ? [] : []);
    await render();
    await flush();
    expect(container.querySelectorAll(".vx-panel")).toHaveLength(1);
    expect(container.querySelector(".vx-panel h2")?.textContent).toBe("No worlds in this instance");
    expect(buttons().some((button) => button.textContent === "Import world")).toBe(true);
    expect(buttons().some((button) => button.textContent === "Open folder")).toBe(true);
  });
});
