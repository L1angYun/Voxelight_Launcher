// @vitest-environment jsdom
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { createLauncherI18n } from "../../i18n";
import { defaults, type Config, type Instance } from "../../lib/launcher";
import { GameSettings } from "./GameSettings";

let root: Root;
let container: HTMLDivElement;

function fixtureConfig(): Config {
  return { ...defaults, gameDirectory: "E:\\Game", gameFolders: [{ path: "E:\\Game", label: "", active: true }] };
}

function instance(overrides: Partial<Instance>): Instance {
  return {
    id: "instance-1",
    name: "Fixture",
    versionId: "1.21.1",
    gameDirectory: "E:\\Game\\instances\\fixture",
    createdAt: "2026-01-01T00:00:00Z",
    category: "",
    notes: "",
    totalPlayTime: 0,
    loader: "fabric",
    loaderVersion: "0.16.9",
    ...overrides,
  };
}

async function render({
  config = fixtureConfig(),
  instances,
  onOpenLibrary = vi.fn(),
  onOpenInstance = vi.fn(),
  scopeName,
  onChange = vi.fn(),
}: {
  config?: Config;
  instances?: Instance[];
  onOpenLibrary?: () => void;
  onOpenInstance?: (id: string, tab?: "settings") => void;
  scopeName?: string;
  onChange?: (next: Config) => void;
} = {}) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  function Harness() {
    const [draft, setDraft] = useState(config);
    return createElement(GameSettings, {
      config: draft,
      instances,
      onChange: (next) => {
        onChange(next);
        setDraft(next);
      },
      onPersisted: vi.fn(async () => {}),
      onPersistedPatch: vi.fn(async () => {}),
      onError: vi.fn(),
      onNotice: vi.fn(),
      onOpenLibrary,
      onOpenInstance,
      scopeName,
    });
  }
  await act(async () => {
    root.render(createElement(I18nextProvider, { i18n }, createElement(Harness)));
  });
}

function button(label: string): HTMLButtonElement {
  const found = Array.from(container.querySelectorAll<HTMLButtonElement>("button"))
    .find((candidate) => candidate.textContent?.trim() === label || candidate.getAttribute("aria-label") === label);
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

describe("Settings > Game", () => {
  it("points folder management at Library instead of listing folders", async () => {
    const onOpenLibrary = vi.fn();
    await render({ onOpenLibrary });
    expect(container.textContent).toContain("Game folders are managed in Library");
    expect(container.querySelector(".vx-game-folders")).toBeNull();
    expect(container.textContent).not.toContain("Folder label");
    expect(container.textContent).not.toContain("Found on this PC");
    await act(async () => button("Open Library").click());
    expect(onOpenLibrary).toHaveBeenCalledTimes(1);
  });

  it("keeps the launch defaults and sends them through onChange", async () => {
    const onChange = vi.fn();
    await render({ onChange });
    const isolation = container.querySelector<HTMLInputElement>('input[aria-label="Version isolation"]')!;
    await act(async () => isolation.click());
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ versionIsolation: false }));
    const width = container.querySelector<HTMLInputElement>('input[aria-label="Game window width"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(width, "1600");
      width.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ screenWidth: 1600 }));
  });

  it("lists only the instances that override a launcher default", async () => {
    const opened: string[] = [];
    const onOpenInstance = (id: string) => { opened.push(id); };
    await render({
      onOpenInstance,
      instances: [
        instance({ id: "plain", name: "Plain" }),
        instance({ id: "custom", name: "Custom", maxMemoryMb: 8192, screenWidth: 1920 }),
      ],
    });
    const rows = [...container.querySelectorAll<HTMLElement>(".vx-settings-overrides .vx-list-row")];
    expect(rows).toHaveLength(1);
    expect(rows[0].textContent).toContain("Custom");
    expect(rows[0].textContent).toContain("Memory");
    expect(rows[0].textContent).toContain("Window");
    expect(rows[0].textContent).not.toContain("Java");
    expect(container.textContent).not.toContain("Plain");
    const open = button("Open");
    expect(open.getAttribute("aria-label")).toBe("Open Custom settings");
    expect(open.querySelector("svg.lucide-arrow-up-right")).not.toBeNull();
    await act(async () => open.click());
    // SettingsPage still types the host callback with one argument.
    expect(opened).toEqual(["custom"]);
  });

  it("opens the instance drawer on its Settings tab when the host passes the tab", async () => {
    const opened: Array<[string, string | undefined]> = [];
    const onOpenInstance = (id: string, tab?: "settings") => { opened.push([id, tab]); };
    await render({
      onOpenInstance,
      instances: [instance({ id: "custom", name: "Custom", maxMemoryMb: 8192 })],
    });
    await act(async () => button("Open").click());
    expect(opened).toEqual([["custom", "settings"]]);
  });

  it("reads every overridden group through the shared instance predicate", async () => {
    await render({
      instances: [
        instance({ id: "java-only", name: "Java Only", javaPath: "C:\\Java\\bin\\java.exe" }),
        instance({ id: "initial-memory", name: "Initial Memory", minMemoryMb: 2048 }),
      ],
    });
    const rows = [...container.querySelectorAll<HTMLElement>(".vx-settings-overrides .vx-list-row")];
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain("Java");
    expect(rows[0].textContent).not.toContain("Memory");
    expect(rows[1].textContent).toContain("Memory");
    expect(rows[1].textContent).not.toContain("Java");
  });

  it("says all instances use the defaults and links the empty state to Library", async () => {
    const onOpenLibrary = vi.fn();
    await render({ instances: [instance({ id: "plain" })], onOpenLibrary });
    expect(container.textContent).toContain("All instances use the defaults.");
    await act(async () => button("Manage in Library").click());
    expect(onOpenLibrary).toHaveBeenCalledTimes(1);
  });

  it("shows the instance scope sentence when Settings was opened from an instance", async () => {
    await render({ instances: [], scopeName: "Custom" });
    expect(container.textContent).toContain("Game folders are managed in Library; Custom overrides these launcher defaults in its own settings.");
    expect(container.querySelectorAll(".vx-settings-folder-line p")).toHaveLength(1);
  });
});
