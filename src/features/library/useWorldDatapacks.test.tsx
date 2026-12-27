// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { command } from "../../lib/launcher";
import { useWorldDatapacks } from "./useWorldDatapacks";

vi.mock("../../lib/launcher", () => ({ command: vi.fn(), desktop: true }));
vi.mock("../../components/ui/ConfirmDialog", () => ({ useConfirm: () => async () => true }));

vi.mock("../../lib/nativePaths", () => ({ pickLauncherPaths: async () => ["D:\\Aurora\\Aurora.zip"] }));

it("shows an unseen Aurora warning once after returning from Downloads", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  vi.mocked(command).mockResolvedValue([]);
  let model!: ReturnType<typeof useWorldDatapacks>;
  function Probe({ world }: { world: string }) {
    model = useWorldDatapacks("1.21", "Aurora", world);
    return null;
  }
  try {
    await act(async () => root.render(<Probe world="Aurora" />));
    let reject!: (cause: unknown) => void;
    vi.mocked(command).mockReturnValueOnce(new Promise((_, fail) => { reject = fail; }));
    let pending!: Promise<void>;
    await act(async () => { pending = model.importDatapacks(); });
    await act(async () => root.render(null));
    reject({ code: "download.cancelled", params: { imported: ["Aurora.zip"] } });
    await pending;
    await act(async () => root.render(<Probe world="Night" />));
    expect(model.checkFiles).toBe("");
    await act(async () => root.render(<StrictMode><Probe world="Aurora" /></StrictMode>));
    expect(model.checkFiles).toBe("Aurora.zip");
    await act(async () => root.render(<Probe world="Aurora" />));
    expect(model.checkFiles).toBe("");
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("rescans after a failed delete and keeps the deletion error", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  const pack = { fileName: "Pack", name: "Pack", isDirectory: true, enabled: true, sizeBytes: 42 };
  vi.mocked(command).mockResolvedValueOnce([pack]).mockRejectedValueOnce({ code: "datapack.notFound" }).mockResolvedValueOnce([]);
  let model!: ReturnType<typeof useWorldDatapacks>;
  function Probe() {
    model = useWorldDatapacks("1.21", undefined, "World");
    return null;
  }
  try {
    await act(async () => root.render(<Probe />));
    expect(model.datapacks).toEqual([pack]);
    await act(async () => model.deleteDatapack(pack, "Delete?"));
    expect(model.datapacks).toEqual([]);
    expect(model.error).toBe("datapack.notFound");
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});
