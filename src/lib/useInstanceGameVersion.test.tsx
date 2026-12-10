// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { looksLikeGameVersion } from "./instanceVersion";

const commandMock = vi.hoisted(() => vi.fn());
vi.mock("./launcher", async importOriginal => ({ ...await importOriginal<typeof import("./launcher")>(), command: commandMock }));

import { GameVersion, resetInstanceGameVersions } from "./useInstanceGameVersion";

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  resetInstanceGameVersions();
  commandMock.mockReset();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("looksLikeGameVersion", () => {
  it("accepts version ids and rejects folder names", () => {
    for (const id of ["1.21.1", "1.8", "26.3", "26.1-snapshot-2", "1.21-pre1", "24w14a", "b1.7.3", "a1.2.6", "rd-132211"]) {
      expect(looksLikeGameVersion(id), id).toBe(true);
    }
    for (const id of ["Fabulously Optimized", "My World", "fabric-loader-0.16.9-1.21.1", ""]) {
      expect(looksLikeGameVersion(id), id).toBe(false);
    }
  });
});

describe("GameVersion", () => {
  it("shows a version folder at once without asking the backend", async () => {
    await act(async () => root.render(<GameVersion instance={{ id: "a", versionId: "fabric-loader-0.16.9-1.21.1", loader: "fabric" }} />));
    expect(container.textContent).toBe("1.21.1");
    expect(commandMock).not.toHaveBeenCalled();
  });

  it("shows the profile's version for a folder named after a pack, never the pack name", async () => {
    let resolve!: (value: { gameVersion: string }) => void;
    commandMock.mockReturnValue(new Promise(done => { resolve = done; }));
    await act(async () => root.render(<GameVersion instance={{ id: "b", versionId: "Fabulously Optimized", loader: "fabric" }} />));
    expect(container.textContent).toBe("");
    await act(async () => resolve({ gameVersion: "1.21.4" }));
    expect(container.textContent).toBe("1.21.4");
    expect(container.querySelector("span")?.title).toBe("Fabulously Optimized");
    expect(commandMock).toHaveBeenCalledWith("get_resource_context", { versionId: "Fabulously Optimized", instanceId: "b" });
  });
});
