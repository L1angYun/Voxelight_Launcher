// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { LumenTrigger } from "./LumenTrigger";

let container: HTMLDivElement, root: Root;

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => { await act(async () => root.unmount()); container.remove(); });

it("opens Lumen and names its shortcut", async () => {
  const onOpen = vi.fn();
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}><LumenTrigger onOpen={onOpen} /></I18nextProvider>));
  const button = container.querySelector<HTMLButtonElement>("button.vx-topbar__lumen")!;
  expect(button.getAttribute("aria-label")).toBe("Open Lumen");
  expect(button.getAttribute("aria-keyshortcuts")).toBe("Control+Shift+K");
  expect(button.title).toBe("Open Lumen (Ctrl+Shift+K)");
  // The mark takes the button's icon size, so it lines up with the other controls.
  const mark = button.querySelector("svg.vx-lumen-mark")!;
  expect(mark.getAttribute("width")).not.toBeNull();
  expect(mark.querySelectorAll("rect")).toHaveLength(13);
  await act(async () => button.click());
  expect(onOpen).toHaveBeenCalledTimes(1);
});
