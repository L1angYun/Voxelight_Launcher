// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { looksLikeGameVersion } from "./instanceVersion";

const commandMock = vi.hoisted(() => vi.fn());
vi.mock("./launcher", async importOriginal => ({ ...await importOriginal<typeof import("./launcher")>(), command: commandMock }));

import { GameVersion, recheckInstanceGameVersions, resetInstanceGameVersions } from "./useInstanceGameVersion";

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

  const pack = { id: "c", versionId: "Some Pack", loader: "fabric" };
  const deferred = () => {
    let resolve!: (value: { gameVersion: string }) => void;
    let reject!: (cause: unknown) => void;
    const promise = new Promise<{ gameVersion: string }>((done, fail) => { resolve = done; reject = fail; });
    return { promise, resolve, reject };
  };

  it("reads the version again after a pack update and keeps the old one on screen meanwhile", async () => {
    commandMock.mockResolvedValueOnce({ gameVersion: "1.20.1" });
    await act(async () => root.render(<GameVersion instance={pack} />));
    expect(container.textContent).toBe("1.20.1");

    const next = deferred();
    commandMock.mockReturnValueOnce(next.promise);
    await act(async () => recheckInstanceGameVersions());
    expect(container.textContent).toBe("1.20.1");
    await act(async () => next.resolve({ gameVersion: "1.21.1" }));
    expect(container.textContent).toBe("1.21.1");
  });

  it("never lets a read begun before an update overwrite the newer one", async () => {
    const before = deferred();
    const after = deferred();
    commandMock.mockReturnValueOnce(before.promise).mockReturnValueOnce(after.promise);
    await act(async () => root.render(<GameVersion instance={pack} />));
    await act(async () => recheckInstanceGameVersions());
    await act(async () => after.resolve({ gameVersion: "1.21.1" }));
    await act(async () => before.resolve({ gameVersion: "1.20.1" }));
    expect(container.textContent).toBe("1.21.1");
  });

  it("tries a failed read again and never blanks a version that was known", async () => {
    commandMock.mockRejectedValueOnce(new Error("busy"));
    await act(async () => root.render(<GameVersion instance={pack} />));
    expect(container.textContent).toBe("");
    commandMock.mockResolvedValueOnce({ gameVersion: "1.21.1" });
    await act(async () => recheckInstanceGameVersions());
    expect(container.textContent).toBe("1.21.1");
    commandMock.mockRejectedValueOnce(new Error("busy"));
    await act(async () => recheckInstanceGameVersions());
    expect(container.textContent).toBe("1.21.1");
  });
});
