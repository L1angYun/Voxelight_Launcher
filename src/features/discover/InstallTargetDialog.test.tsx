// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { command } from "../../lib/launcher";
import { InstallTargetDialog } from "./InstallTargetDialog";
import type { ResourceTargetFlow } from "./types";

vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => ({
    resourceProgress: null,
    manifest: { latestRelease: "1.21.1", latestSnapshot: "", versions: [] },
    selectedVersionId: "1.21.1",
    selectedInstance: { id: "fixture-instance" },
    data: {
      config: {
        gameDirectory: "C:\\SyntheticFixture\\Main\\.minecraft",
        gameFolders: [{ path: "C:\\SyntheticFixture\\Main\\.minecraft", label: "Main", active: true }],
      },
    },
  }),
}));
vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(async (name: string) => name === "list_loader_versions" ? [{ id: "0.16.9", stable: true, recommended: true }] : null),
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: React.ReactNode; className?: string }) => <div className={className}>{children}</div>,
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(async () => {}) }));

const flow: ResourceTargetFlow = {
  selectionKept: () => true,
  id: 7,
  open: true,
  status: "choose",
  source: "modrinth",
  resourceType: "mod",
  project: {
    project_id: "sodium", slug: "sodium", title: "Sodium", description: "Rendering optimization",
    icon_url: null, downloads: 1200, author: "Author", project_type: "mod", versions: ["1.21.1"],
  },
  requiredDependencies: 3,
  plan: {
    projectId: "sodium", title: "Sodium", projectType: "mod", manifestUnavailable: false,
    targets: [
      { kind: "instance", instanceId: "fixture-instance", versionId: "1.21.1", name: "Fixture world",
        gameVersion: "1.21.1", loader: "fabric", compatible: true },
      { kind: "instance", instanceId: "vanilla", versionId: "1.21.1", name: "Vanilla world",
        gameVersion: "1.21.1", loader: null, compatible: false, reason: "vanilla" },
    ],
    suggestion: { loader: "fabric", gameVersion: "1.21.1", name: "Sodium", matrix: [{ loader: "fabric", gameVersions: ["1.21.1"] }] },
  },
};

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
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
  vi.unstubAllGlobals();
});

async function render(props: Partial<Parameters<typeof InstallTargetDialog>[0]> = {}) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>
    <InstallTargetDialog flow={flow} onClose={vi.fn()} onInstall={vi.fn(async () => {})}
      onCreate={vi.fn(async () => {})} onCancel={vi.fn(async () => {})} onCreateInstance={vi.fn()} {...props} />
  </I18nextProvider>));
  return container.querySelector<HTMLDialogElement>(".vx-install-target")!;
}

it("shows the compatible count, the dependency summary and the counted primary action", async () => {
  const dialog = await render();
  expect(dialog.open).toBe(true);
  expect(dialog.querySelector(".vx-install-target__section h3")?.textContent).toBe("1 of 2 compatible");
  expect(dialog.querySelector(".vx-install-target__deps")?.textContent).toBe("Also installs 3 required dependencies");
  const primary = [...dialog.querySelectorAll<HTMLButtonElement>(".vx-dialog__footer button")].find(button => button.textContent === "Install 4 projects");
  expect(primary).toBeDefined();
  expect(primary?.disabled).toBe(false);
  // New instance remains the last option of the same radio group.
  const radios = [...dialog.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
  expect(radios).toHaveLength(2);
  expect(radios[1].textContent).toContain("New instance");
});

it("names the browsed instance's folder for a manual download, not the selected one's", async () => {
  const plan = { ...flow.plan!, manualOnly: true, targets: [flow.plan!.targets[0],
    { ...flow.plan!.targets[0], instanceId: "browsed", name: "Browsed world" }] };
  const dialog = await render({ flow: { ...flow, plan }, boundInstanceId: "browsed" });
  expect(dialog.textContent).toContain("Browsed world");
  expect(dialog.textContent).not.toContain("Fixture world");
});

it.each(["Pack: Lite", "a".repeat(65), "包".repeat(52)])("requires a valid new folder before creating %s", async (name) => {
  const plan = { ...flow.plan!, targets: [], suggestion: { ...flow.plan!.suggestion!, name } };
  const dialog = await render({ flow: { ...flow, plan } });
  const create = [...dialog.querySelectorAll<HTMLButtonElement>("button")].find(item => item.textContent === "Install 4 projects")!;
  expect(create.disabled).toBe(true);
  const input = dialog.querySelector<HTMLInputElement>('input[name="resource-instance-name"]')!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "Pack Lite");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(create.disabled).toBe(false);
});

it("retries the loader versions of a new instance after a failure", async () => {
  vi.mocked(command).mockRejectedValueOnce({ code: "internal.unexpected" });
  const plan = { ...flow.plan!, targets: [] };
  const dialog = await render({ flow: { ...flow, plan } });
  const button = (text: string) => [...dialog.querySelectorAll<HTMLButtonElement>("button")].find(item => item.textContent === text)!;
  expect(button("Install 4 projects").disabled).toBe(true);
  await act(async () => button("Retry").click());
  expect(button("Install 4 projects").disabled).toBe(false);
  expect(button("Retry")).toBeUndefined();
});

it("marks loader versions the launcher cannot install and says when none can be", async () => {
  const plan = { ...flow.plan!, targets: [] };
  const only = [{ id: "7.7.2.682", stable: true, recommended: false, supported: false }];
  vi.mocked(command).mockResolvedValueOnce([...only, { id: "7.8.1.738", stable: true, recommended: false, supported: true }]);
  let dialog = await render({ flow: { ...flow, plan } });
  const version = () => dialog.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Loader version"]')!;
  expect(version().textContent).toContain("7.8.1.738");
  expect(dialog.textContent).not.toContain("No loader versions are available");
  vi.spyOn(version(), "getBoundingClientRect").mockReturnValue(new DOMRect(24, 300, 260, 48));
  await act(async () => version().click());
  const options = [...document.querySelectorAll('[role="listbox"][aria-label="Loader version"] [role="option"]')];
  const unsupported = options.find(option => option.textContent?.includes("7.7.2.682"));
  expect(unsupported?.textContent).toContain("Not supported");
  expect(unsupported?.getAttribute("aria-disabled")).toBe("true");
  vi.mocked(command).mockResolvedValueOnce(only);
  dialog = await render({ flow: { ...flow, id: 8, plan } });
  expect(dialog.textContent).toContain("No loader versions are available for this game version.");
  expect([...dialog.querySelectorAll<HTMLButtonElement>("button")].find(item => item.textContent === "Install 4 projects")!.disabled).toBe(true);
});

it("shows the active game folder when New instance is selected and keeps the counted primary", async () => {
  const dialog = await render();
  const create = [...dialog.querySelectorAll<HTMLButtonElement>('[role="radio"]')][1];
  await act(async () => create.click());
  const folder = dialog.querySelector(".vx-install-target__folder")!;
  expect(folder.textContent).toContain("Install into game folder");
  expect(folder.textContent).toContain("Main");
  expect(folder.textContent).toContain("C:\\SyntheticFixture\\Main\\.minecraft");
  const primary = [...dialog.querySelectorAll<HTMLButtonElement>(".vx-dialog__footer button")].find(button => button.textContent === "Install 4 projects");
  expect(primary).toBeDefined();
});

it("opens the new-instance form in place of a jump, with its loader parts that come and go", async () => {
  const dialog = await render();
  expect(dialog.querySelector(".vx-install-target__create")).toBeNull();
  const create = [...dialog.querySelectorAll<HTMLButtonElement>('[role="radio"]')][1];
  await act(async () => create.click());
  const form = dialog.querySelector(".vx-install-target__create")!;
  expect(form.closest(".vx-collapse")).not.toBeNull();
  // The loader version opens and closes with the loader choice, in the form's column.
  const loaderVersion = dialog.querySelector('[role="combobox"][aria-label="Loader version"]')!;
  expect(loaderVersion.closest(".vx-collapse")?.parentElement).toBe(form);
});
