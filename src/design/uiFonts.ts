// SPDX-License-Identifier: GPL-3.0-only
import { useEffect, useState } from "react";

/**
 * The two MiSans faces in use (fonts.css declares 400 and 600 only) and the two files
 * index.html preloads. "MiSans Latin" shares those files, so naming both families loads
 * whichever the locale's --font-ui uses without a second download.
 */
export const UI_FONT_FACES = ['400 14px MiSans, "MiSans Latin"', '600 14px MiSans, "MiSans Latin"'] as const;
/** The longest the first non-intro reveal waits for the faces. */
export const UI_FONT_WAIT_MS = 300;

type FontLoader = Pick<FontFaceSet, "load" | "check">;

function documentFonts(): FontLoader | undefined {
  return typeof document === "undefined" ? undefined : document.fonts;
}

/** True once both faces are in, or when there is no Font Loading API to wait on. */
export function uiFontsSettled(fonts: FontLoader | undefined = documentFonts()): boolean {
  if (typeof fonts?.load !== "function") return true;
  try {
    return UI_FONT_FACES.every((face) => fonts.check(face));
  } catch {
    return false;
  }
}

/**
 * Calls `done` once both faces have loaded (or failed), or after `timeoutMs`, whichever
 * comes first. Returns a cancel function.
 */
export function waitForUiFonts(done: () => void, fonts: FontLoader | undefined = documentFonts(), timeoutMs = UI_FONT_WAIT_MS): () => void {
  if (typeof fonts?.load !== "function") {
    done();
    return () => {};
  }
  let active = true;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const deadline = new Promise<void>((resolve) => { timer = setTimeout(resolve, timeoutMs); });
  const faces = Promise.allSettled(UI_FONT_FACES.map((face) => fonts.load(face)));
  void Promise.race([faces, deadline]).then(() => {
    clearTimeout(timer);
    if (active) done();
  });
  return () => {
    active = false;
    clearTimeout(timer);
  };
}

/**
 * MiSans uses font-display: block, so text stays invisible until its face arrives. The
 * shell holds its first non-intro reveal on this, at most UI_FONT_WAIT_MS, so the
 * navigation never paints in a fallback face and then reflows. Once true it stays true.
 */
export function useUiFontsReady(): boolean {
  const [ready, setReady] = useState(() => uiFontsSettled());
  useEffect(() => {
    if (ready) return;
    return waitForUiFonts(() => setReady(true));
  }, [ready]);
  return ready;
}
