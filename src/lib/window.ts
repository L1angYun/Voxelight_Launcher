import { getCurrentWindow } from "@tauri-apps/api/window";
import { desktop } from "./launcher";

let revealed = false;
let revealing: Promise<boolean> | null = null;

export function getLauncherWindow(): ReturnType<typeof getCurrentWindow> | null {
  if (!desktop) return null;
  try {
    return getCurrentWindow();
  } catch {
    return null;
  }
}

export function resetWindowRevealForTest(): void {
  revealed = false;
  revealing = null;
}

/** Shows the window once. An attempt that fails leaves the next one free to try. */
export function revealLauncherWindow(): Promise<boolean> {
  if (revealed) return Promise.resolve(false);
  if (revealing) return revealing;
  const win = getLauncherWindow();
  if (!win) return Promise.resolve(false);
  const attempt = (async () => {
    try {
      await win.show();
    } catch {
      return false;
    }
    revealed = true;
    // The window is on screen; without focus it only needs a click.
    await win.setFocus().catch(() => {});
    return true;
  })().finally(() => { revealing = null; });
  revealing = attempt;
  return attempt;
}
