// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { command } from "../lib/launcher";
import { InstanceIcon, InstanceIconCacheProvider } from "./InstanceIcon";
import { GLYPHS } from "./InstanceIconTiles";

vi.mock("../lib/launcher", () => ({ desktop: true, command: vi.fn() }));
const readIcon = vi.mocked(command);
const imageUrl = "data:image/png;base64,fixture";

let container: HTMLDivElement;
let root: Root;

function icon(id: string, loader?: string | null, versionId = "1.21.1", iconPath?: string, createdAt = "2026-11-01") {
  return <InstanceIcon instance={{ id, loader, versionId, iconPath, createdAt }} />;
}

function family() {
  return container.querySelector(".vx-instance-icon-tile")?.getAttribute("data-family");
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  readIcon.mockReset().mockResolvedValue(null);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("default icon glyphs", () => {
  it("draws every loader as a distinct 5×5 glyph of lit cells", () => {
    const seen = new Set<string>();
    for (const [family, rows] of Object.entries(GLYPHS)) {
      expect(rows, family).toHaveLength(5);
      for (const row of rows) expect(row, family).toMatch(/^[#+.]{5}$/);
      expect(rows.join("").replace(/[^#+]/g, "").length, family).toBeGreaterThanOrEqual(9);
      seen.add(rows.join("|"));
    }
    expect(seen.size).toBe(Object.keys(GLYPHS).length);
  });

  it("lights the glyph row by row inside a ring of unlit lattice dots", async () => {
    await act(async () => root.render(icon("world", "fabric")));
    const cells = [...container.querySelectorAll<SVGPathElement>(".vx-instance-icon-tile__cell")];
    expect(cells.map(cell => cell.style.getPropertyValue("--vx-glyph-row"))).toEqual(["0", "1", "2", "3", "4"]);
    // 49 lattice places, 13 of them lit by the weave.
    expect(container.querySelectorAll(".vx-instance-icon-tile__dot")).toHaveLength(36);
  });
});

describe("InstanceIcon", () => {
  it.each([
    ["vanilla", "vanilla"], [" Fabric ", "fabric"], ["Forge", "forge"],
    ["NeoForge", "neoforge"], ["Quilt", "quilt"], ["OptiFine", "optifine"],
    ["unknown", "other"], ["LiteLoader", "other"], [null, "vanilla"],
  ])("maps %s to the %s tile", async (loader, expected) => {
    await act(async () => root.render(icon("world", loader)));
    const svg = container.querySelector("svg");
    expect(family()).toBe(expected);
    expect(svg?.getAttribute("viewBox")).toBe("0 0 48 48");
    expect(svg?.querySelector(".vx-instance-icon-tile__cell")).not.toBeNull();
    expect(container.firstElementChild?.getAttribute("aria-hidden")).toBe("true");
  });

  it("asks for the icon another launcher keeps when the instance has none of its own", async () => {
    readIcon.mockResolvedValue(imageUrl);
    await act(async () => root.render(icon("world", "fabric")));
    expect(readIcon).toHaveBeenCalledWith("read_instance_icon", { instanceId: "world", iconPath: null });
    expect(container.querySelector("img")?.getAttribute("src")).toBe(imageUrl);
  });

  it.each([
    ["fabric-loader-0.19.3-26.2", "fabric"], ["26.2-fabric-0.19.3", "fabric"],
    ["quilt-loader-0.26.4-1.21.1", "quilt"], ["1.20.1-forge-47.2.0", "forge"],
    ["neoforge-21.1.77", "neoforge"], ["1.20.4-OptiFine_HD_U_I7", "optifine"],
    ["1.20.4-notoptifine_HD_U_I7", "vanilla"],
  ])("recognizes the loader in the %s version folder", async (versionId, expected) => {
    await act(async () => root.render(icon("world", null, versionId)));
    expect(family()).toBe(expected);
  });

  it("renders the native icon as a decorative image", async () => {
    readIcon.mockResolvedValue(imageUrl);
    await act(async () => root.render(icon("world", "forge", "1.21.1", "icon.png")));
    expect(readIcon).toHaveBeenCalledWith("read_instance_icon", { instanceId: "world", iconPath: "icon.png" });
    expect(container.querySelector("img")?.getAttribute("src")).toBe(imageUrl);
    expect(container.querySelector("img")?.getAttribute("alt")).toBe("");
    // The tile gives way to the picture, then leaves the page.
    expect(container.querySelector(".vx-instance-icon")?.hasAttribute("data-arriving")).toBe(true);
    expect(family()).toBe("forge");
    for (const type of ["animationend", "webkitAnimationEnd"]) {
      act(() => { container.querySelector("img")!.dispatchEvent(new Event(type, { bubbles: true })); });
    }
    expect(container.querySelector(".vx-instance-icon")?.hasAttribute("data-arriving")).toBe(false);
    expect(family()).toBeUndefined();
  });

  it.each(["missing", "rejected"])("renders the default tile when the native read is %s", async (result) => {
    if (result === "missing") readIcon.mockResolvedValue(null);
    else readIcon.mockRejectedValue(new Error("Cannot read icon"));
    await act(async () => root.render(icon("world", "forge", "1.21.1", "icon.png")));
    expect(container.querySelector("img")).toBeNull();
    expect(family()).toBe("forge");
  });

  it("shares a failed image fallback across simultaneous icons and remounts", async () => {
    readIcon.mockResolvedValue(imageUrl);
    function render(show: boolean, iconPath = "broken.png") {
      return act(async () => root.render(<InstanceIconCacheProvider>
        {show && <section>{icon("world", "quilt", "1.21.1", iconPath)}</section>}
        {show && <aside>{icon("world", "quilt", "1.21.1", iconPath)}</aside>}
      </InstanceIconCacheProvider>));
    }
    await render(true);
    expect(container.querySelectorAll("img")).toHaveLength(2);
    act(() => container.querySelector("img")!.dispatchEvent(new Event("error")));
    expect(container.querySelectorAll("img")).toHaveLength(0);
    expect(container.querySelectorAll('[data-family="quilt"]')).toHaveLength(2);
    readIcon.mockClear();
    await render(false);
    await render(true);
    expect(readIcon).not.toHaveBeenCalled();
    expect(container.querySelectorAll('[data-family="quilt"]')).toHaveLength(2);
    await render(true, "replacement.png");
    expect(container.querySelectorAll("img")).toHaveLength(2);
  });

  it("bounds inactive Aurora entries even when no icon was found", async () => {
    readIcon.mockResolvedValue(null);
    const render = (count: number) => act(async () => root.render(<InstanceIconCacheProvider>
      {Array.from({ length: count }, (_, index) => <div key={index}>{icon("Aurora" + index, "fabric")}</div>)}
    </InstanceIconCacheProvider>));
    await render(257);
    expect(readIcon).toHaveBeenCalledTimes(257);
    readIcon.mockClear();
    await render(0);
    await render(1);
    expect(readIcon).toHaveBeenCalledOnce();
  });

  it("reads a superseded Aurora icon path again when it returns", async () => {
    readIcon.mockResolvedValue(imageUrl);
    const render = (path: string) => act(async () => root.render(<InstanceIconCacheProvider>
      {icon("Aurora", "fabric", "1.21.1", path)}
    </InstanceIconCacheProvider>));
    await render("first.png");
    await render("second.png");
    await render("first.png");
    expect(readIcon).toHaveBeenCalledTimes(3);
  });

  it("shows a known picture at once when the instance appears somewhere else", async () => {
    readIcon.mockResolvedValue(imageUrl);
    const render = (show: boolean) => act(async () => root.render(<InstanceIconCacheProvider>
      {show && icon("world", "fabric")}
    </InstanceIconCacheProvider>));
    await render(true);
    await render(false);
    readIcon.mockClear();
    await render(true);
    expect(readIcon).not.toHaveBeenCalled();
    expect(container.querySelector("img")?.getAttribute("src")).toBe(imageUrl);
    expect(family()).toBeUndefined();
  });

  it("reads the icons again when the user comes back from another launcher", async () => {
    const replacement = "data:image/png;base64,replacement";
    readIcon.mockResolvedValueOnce(null).mockResolvedValueOnce(imageUrl).mockResolvedValueOnce(replacement).mockResolvedValue(null);
    await act(async () => root.render(<InstanceIconCacheProvider>{icon("world", "fabric")}</InstanceIconCacheProvider>));
    const image = () => container.querySelector("img")?.getAttribute("src");
    const back = async () => {
      await act(async () => { window.dispatchEvent(new Event("blur")); });
      await act(async () => { window.dispatchEvent(new Event("focus")); });
    };
    expect(image()).toBeUndefined();
    // A focus without leaving first, such as a click into the page, asks nothing.
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    expect(readIcon).toHaveBeenCalledTimes(1);
    await back();
    expect(image()).toBe(imageUrl);
    await back();
    expect(image()).toBe(replacement);
    await back();
    expect(image()).toBeUndefined();
    expect(family()).toBe("fabric");
  });

  it("does not bring a damaged picture back when it is read again", async () => {
    readIcon.mockResolvedValue(imageUrl);
    await act(async () => root.render(<InstanceIconCacheProvider>{icon("world", "fabric")}</InstanceIconCacheProvider>));
    act(() => container.querySelector("img")!.dispatchEvent(new Event("error")));
    await act(async () => { window.dispatchEvent(new Event("blur")); });
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    expect(readIcon).toHaveBeenCalledTimes(2);
    expect(container.querySelector("img")).toBeNull();
    expect(family()).toBe("fabric");
  });

  it("ignores a native reply for the previous icon path", async () => {
    let finishPrevious!: (value: string) => void;
    readIcon.mockReturnValueOnce(new Promise(resolve => { finishPrevious = resolve; }));
    readIcon.mockResolvedValue("data:image/png;base64,replacement");
    await act(async () => root.render(icon("world", "forge", "1.21.1", "previous.png")));
    await act(async () => root.render(icon("world", "forge", "1.21.1", "replacement.png")));
    await act(async () => finishPrevious(imageUrl));
    expect(container.querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,replacement");
  });

  it("retries the same icon path when the pack is reinstalled", async () => {
    readIcon.mockResolvedValueOnce(null).mockResolvedValueOnce(imageUrl);
    function render(createdAt: string) {
      return act(async () => root.render(<InstanceIconCacheProvider>
        {icon("world", "forge", "1.21.1", "icon.png", createdAt)}
      </InstanceIconCacheProvider>));
    }
    await render("2026-11-01");
    expect(family()).toBe("forge");
    await render("2026-11-02");
    expect(container.querySelector("img")?.getAttribute("src")).toBe(imageUrl);
  });
});
