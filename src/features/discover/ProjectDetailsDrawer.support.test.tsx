// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import type { ResourceProject } from "../../lib/launcher";
import { ProjectDetailsDrawer } from "./ProjectDetailsDrawer";
import type { ResourceProjectDetails } from "./types";

vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));

const project: ResourceProject = {
  project_id: "aurora", slug: "aurora", title: "Aurora", description: "Night sky",
  author: "Project team", icon_url: null, downloads: 50, project_type: "mod", versions: [],
};
const details: ResourceProjectDetails = {
  project, dependencies: [], versions: [{
    id: "build-1", name: "Aurora 1", versionNumber: "1", datePublished: "2026-01-01",
    gameVersions: ["1.20.1"], loaders: ["fabric"], compatible: false,
  }],
};
const actions = {
  onInstall: vi.fn(), onInstallVersion: vi.fn(), onLoadMoreVersions: vi.fn(), onRetry: vi.fn(), onClose: vi.fn(),
};
const onShowSupport = vi.fn();
let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

async function render(props: Partial<Parameters<typeof ProjectDetailsDrawer>[0]>) {
  const i18n = createLauncherI18n("zh-CN", "zh-CN");
  await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>
    <ProjectDetailsDrawer project={project} source="modrinth" targetName="World" targetKind="instance"
      loading={false} error="" onShowSupport={onShowSupport} {...actions} {...props} />
  </I18nextProvider>));
  return container.querySelector<HTMLDialogElement>(".vx-project-details")!;
}

function supportButton(dialog: HTMLDialogElement) {
  return dialog.querySelector<HTMLButtonElement>('button[data-mod-support="details"]');
}

it.each([
  { state: "loading", props: { loading: true } },
  { state: "unavailable", props: { source: "curseforge" as const, error: "No details" } },
  { state: "empty", props: { details: { ...details, versions: [] }, targetFixed: true } },
  { state: "already installed", props: { details, added: true } },
])("opens support independently when project details are $state", async ({ props }) => {
  const dialog = await render(props);
  const button = supportButton(dialog);
  expect(button).not.toBeNull();
  expect(button!.textContent).toBe("支持版本");
  expect(button!.getAttribute("aria-label")).toBe("查看 Aurora 支持的游戏版本");
  expect(button!.getAttribute("aria-haspopup")).toBe("dialog");
  expect(button!.disabled).toBe(false);
  expect(onShowSupport).not.toHaveBeenCalled();
  await act(async () => button!.click());
  expect(onShowSupport.mock.calls).toEqual([[]]);
  for (const action of Object.values(actions)) expect(action).not.toHaveBeenCalled();
  expect(dialog.open).toBe(true);
});

it("keeps the instance-only filter and incompatible install actions intact when viewing support", async () => {
  const dialog = await render({ details, targetFixed: true,
    instances: [{ id: "world", name: "World", gameVersion: "1.21.1", loader: "fabric" }] });
  const filter = dialog.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
  const install = dialog.querySelector<HTMLButtonElement>(".vx-project-details__version-row button")!;
  expect(install.disabled).toBe(true);
  await act(async () => filter.click());
  expect(dialog.querySelector(".vx-project-details__version-empty")).not.toBeNull();
  const support = supportButton(dialog);
  expect(support).not.toBeNull();
  await act(async () => support!.click());
  expect(onShowSupport).toHaveBeenCalledOnce();
  expect(filter.checked).toBe(true);
  expect(dialog.querySelector(".vx-project-details__version-row")).toBeNull();
  expect(dialog.querySelector<HTMLButtonElement>(".vx-dialog__footer button:disabled")).not.toBeNull();
  for (const action of Object.values(actions)) expect(action).not.toHaveBeenCalled();
});

it("uses the current project while its versions are loading and another installation is running", async () => {
  await render({ details });
  const showCurrent = vi.fn();
  const dialog = await render({
    project: { ...project, project_id: "polar", slug: "polar", title: "Polar" },
    source: "curseforge", loading: true, waiting: true, onShowSupport: showCurrent,
  });
  const button = supportButton(dialog)!;
  expect(button.getAttribute("aria-label")).toBe("查看 Polar 支持的游戏版本");
  expect(button.title).toBe(button.getAttribute("aria-label"));
  await act(async () => button.click());
  expect(showCurrent.mock.calls).toEqual([[]]);
  expect(onShowSupport).not.toHaveBeenCalled();
  for (const action of Object.values(actions)) expect(action).not.toHaveBeenCalled();
});

it.each(["shader", "resourcepack", "modpack"])("omits mod support for %s", async (project_type) => {
  expect(supportButton(await render({ project: { ...project, project_type } }))).toBeNull();
});

it("omits the support action when no handler is provided", async () => {
  expect(supportButton(await render({ onShowSupport: undefined }))).toBeNull();
});
