// SPDX-License-Identifier: GPL-3.0-only
import { useEffect, useRef, useState, type CSSProperties } from "react";
import { command } from "../lib/launcher";
import { notifyAmbientStateChanged, registerCustomBackdropGrid } from "../visual/ambient/ambientController";
import { measureBackdrop, photoBarTint, scrimStyle } from "./backgroundBackdrop";
import { useLauncher } from "./controller/LauncherProvider";
import { useAppearance } from "./AppearanceProvider";
import type { NavigationPage } from "./FloatingNav";
import "./home-background.css";

/** Settings dispatches this after `set_launcher_background` succeeds with the
 *  same path, so re-picking a file whose contents changed on disk still
 *  refreshes the background. Defined as a literal in both places to keep the
 *  settings section independent from this component and its stylesheet. */
const REFRESH_EVENT = "vx:home-background-refresh";
const CROSSFADE_MS = 220;
/** Owner A/B 2026-12-11 chose B: over a photo the dark top bar deepens with
 *  the photo's own hue; ?bar-tint=neutral keeps the neutral panel (A). */
const PHOTO_BAR_TINT_VAR = "--vx-bar-photo-tint";
const PHOTO_PANEL_FROST_VAR = "--vx-photo-panel-frost";
function photoBarTintEnabled() {
  return typeof window === "undefined" || new URLSearchParams(window.location.search).get("bar-tint") !== "neutral";
}

interface LoadedImage {
  url: string;
  backgroundImage: string;
}

interface OutgoingImage {
  backgroundImage: string;
  token: number;
}

/**
 * Shows the user-selected launcher background across all pages, with
 * configurable blur, dim scrim, and optional slow drift.
 */
export function AppBackground({ onImageShownChange }: {
  page?: NavigationPage;
  /** Tells the shell an image is shown (no cold intro; the world pauses only
   *  when the user turned it off over the image). */
  onImageShownChange?: (shown: boolean) => void;
}) {
  const { bootstrapped, config } = useLauncher();
  const { effects, reducedMotion, highContrast } = useAppearance();
  const staticMotion = effects !== "full" || reducedMotion || highContrast;
  const blurPx = config.backgroundBlur ?? 8;
  const dim = config.backgroundDim ?? 35;
  const drift = !staticMotion && Boolean(config.backgroundDrift);
  const [image, setImage] = useState<LoadedImage | null>(null);
  const [outgoing, setOutgoing] = useState<OutgoingImage | null>(null);
  const [refresh, setRefresh] = useState(0);
  const generation = useRef(0);
  const swapToken = useRef(0);
  const currentImageRef = useRef<LoadedImage | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  /** The decoded photo behind `image`, measured for the glass contrast solver. */
  const decodedRef = useRef<HTMLImageElement | null>(null);
  const [photoTint] = useState(photoBarTintEnabled);
  const canCrossfadeRef = useRef(false);
  canCrossfadeRef.current = !staticMotion;

  useEffect(() => {
    const requestRefresh = () => setRefresh((value) => value + 1);
    window.addEventListener(REFRESH_EVENT, requestRefresh);
    return () => window.removeEventListener(REFRESH_EVENT, requestRefresh);
  }, []);

  useEffect(() => {
    if (!bootstrapped) return;
    const request = ++generation.current;
    let active = true;
    let preload: HTMLImageElement | null = null;
    const isCurrent = () => active && request === generation.current;
    const releasePreload = () => {
      if (!preload) return;
      preload.onload = null;
      preload.onerror = null;
      preload = null;
    };
    const commitImage = (nextUrl: string | null) => {
      const previous = currentImageRef.current;
      if (!nextUrl) {
        currentImageRef.current = null;
        decodedRef.current = null;
        setOutgoing(null);
        setImage(null);
        return;
      }
      if (previous?.url === nextUrl) return;
      // Build the CSS string once per loaded image so progress/log-driven
      // renders never re-stringify a multi-MB data URL.
      const next: LoadedImage = {
        url: nextUrl,
        backgroundImage: `url(${JSON.stringify(nextUrl)})`,
      };
      currentImageRef.current = next;
      if (previous && canCrossfadeRef.current) {
        setOutgoing({ backgroundImage: previous.backgroundImage, token: ++swapToken.current });
      } else {
        setOutgoing(null);
      }
      setImage(next);
    };

    void command<string | null>("get_launcher_background")
      .then((url) => {
        if (!isCurrent()) return;
        if (!url) {
          commitImage(null);
          return;
        }
        preload = new Image();
        preload.onload = () => {
          const decoded = preload;
          releasePreload();
          if (!isCurrent()) return;
          decodedRef.current = decoded;
          commitImage(url);
        };
        preload.onerror = () => {
          releasePreload();
          if (isCurrent()) commitImage(null);
        };
        preload.src = url;
      })
      .catch(() => {
        if (isCurrent()) commitImage(null);
      });

    return () => {
      active = false;
      releasePreload();
    };
  }, [bootstrapped, config.customBackground, refresh]);

  useEffect(() => {
    if (!outgoing) return;
    if (staticMotion || !image) {
      setOutgoing(null);
      return;
    }
    const timer = window.setTimeout(() => setOutgoing(null), CROSSFADE_MS);
    return () => window.clearTimeout(timer);
  }, [outgoing, staticMotion, image]);

  useEffect(() => {
    onImageShownChange?.(Boolean(image));
  }, [image, onImageShownChange]);

  // Glass over the photo is tinted against the photo itself (as dimmed and
  // scrimmed), so the top bar can stay clear frost over calm images and only
  // deepens where a bright patch would wash out its labels.
  useEffect(() => {
    const host = hostRef.current;
    const decoded = decodedRef.current;
    if (!image || !host || !decoded) return;
    let frame = 0;
    let timer = 0;
    const shell = host.parentElement;
    const measure = () => {
      frame = 0;
      const measured = measureBackdrop(host, decoded, blurPx, dim / 100);
      registerCustomBackdropGrid(measured?.grid ?? null);
      if (photoTint && measured) shell?.style.setProperty(PHOTO_BAR_TINT_VAR, photoBarTint(measured.barColor));
      else shell?.style.removeProperty(PHOTO_BAR_TINT_VAR);
      if (measured) shell?.style.setProperty(PHOTO_PANEL_FROST_VAR, String(measured.panelFrost) + "%");
      else shell?.style.removeProperty(PHOTO_PANEL_FROST_VAR);
      notifyAmbientStateChanged();
    };
    const schedule = () => {
      if (!frame) frame = requestAnimationFrame(measure);
    };
    const settle = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(schedule, 120);
    };
    schedule();
    window.addEventListener("resize", settle);
    // The ink under the scrim follows the theme, which can land after this commit.
    const themeObserver = typeof MutationObserver === "undefined" ? null : new MutationObserver(settle);
    themeObserver?.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    return () => {
      cancelAnimationFrame(frame);
      window.clearTimeout(timer);
      window.removeEventListener("resize", settle);
      themeObserver?.disconnect();
      shell?.style.removeProperty(PHOTO_BAR_TINT_VAR);
      shell?.style.removeProperty(PHOTO_PANEL_FROST_VAR);
      registerCustomBackdropGrid(null);
      notifyAmbientStateChanged();
    };
  }, [image, blurPx, dim, photoTint]);

  if (!image) return null;

  return (
    <div
      ref={hostRef}
      className="vx-app-background vx-home-background"
      data-app-background=""
      data-home-background=""
      data-visible="true"
      data-motion={staticMotion ? "reduced" : "full"}
      data-drift={drift ? "true" : "false"}
      data-world={config.backgroundWorld === false ? "hidden" : "shown"}
      data-bar-tint={photoTint ? "photo" : undefined}
      aria-hidden="true"
      style={{
        "--background-blur-px": String(blurPx),
        "--background-dim": (dim / 100).toFixed(2),
        ...scrimStyle(),
        opacity: 1,
        pointerEvents: "none",
      } as CSSProperties}
    >
      <span
        className="vx-app-background__image"
        data-app-background-image=""
        style={{ backgroundImage: image.backgroundImage }}
      />
      {outgoing && !staticMotion ? (
        <span
          key={outgoing.token}
          className="vx-app-background__outgoing vx-home-background__outgoing"
          data-home-background-outgoing=""
          style={{ backgroundImage: outgoing.backgroundImage }}
          onAnimationEnd={() => setOutgoing(null)}
        />
      ) : null}
    </div>
  );
}

export const HomeBackground = AppBackground;
