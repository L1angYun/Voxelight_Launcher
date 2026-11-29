import { getCurrentWindow } from "@tauri-apps/api/window";
import { desktop } from "./launcher";

let revealed = false;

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
}

export async function revealLauncherWindow(): Promise<boolean> {
  if (revealed) return false;
  const win = getLauncherWindow();
  if (!win) return false;
  revealed = true;
  try {
    await win.show();
    await win.setFocus();
    return true;
  } catch {
    return false;
  }
}
