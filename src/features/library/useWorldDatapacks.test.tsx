// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { command } from "../../lib/launcher";
import { useWorldDatapacks } from "./useWorldDatapacks";

vi.mock("../../lib/launcher", () => ({ command: vi.fn(), desktop: true }));
vi.mock("../../components/ui/ConfirmDialog", () => ({ useConfirm: () => async () => true }));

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
