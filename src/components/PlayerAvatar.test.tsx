// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act } from "react";
import { readFileSync } from "node:fs";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../i18n";
import { PlayerAvatar } from "./PlayerAvatar";

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("PlayerAvatar", () => {
  it("uses the neutral placeholder class and non-white tokens before skin loads", async () => {
    const i18n = createLauncherI18n("zh-CN", "zh-CN");
    await i18n.initPromise;
    await act(async () => {
      root.render(
        <I18nextProvider i18n={i18n}>
          <PlayerAvatar username="Steve" size={20} />
        </I18nextProvider>,
      );
    });
    const avatar = container.querySelector<HTMLElement>(".player-avatar");
    expect(avatar).not.toBeNull();
    expect(avatar!.classList.contains("player-avatar--placeholder")).toBe(true);
    expect(avatar!.querySelector("svg")).not.toBeNull();
    expect(avatar!.querySelector(".player-avatar-head")).toBeNull();

    const css = readFileSync("src/components/PlayerAvatar.css", "utf8");
    expect(css).toContain("background: var(--fill-selected)");
    expect(css).toContain("color: var(--text-tertiary)");
    expect(css).not.toContain("--surface-solid");
    expect(css).not.toContain("--surface-overlay");
  });
});
