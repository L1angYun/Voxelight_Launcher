import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { I18nextProvider } from "react-i18next";
import { MotionConfig } from "motion/react";
import { useMotionTier } from "../design/useMotionTier";
import { command, desktop, events, type SystemAppearance } from "../lib/launcher";
import { playSound } from "../lib/sounds";
import { createLauncherI18n } from "../i18n";
import { LauncherProvider, useLauncher } from "./controller/LauncherProvider";
import { AppearanceProvider, defaultSystemAppearance, useAppearance } from "./AppearanceProvider";
import { OvertureProvider } from "../visual/overture/OvertureProvider";
import { GlassProvider, setBackdropLuminanceProvider } from "../visual/glass/GlassSystem";
import type { GlassRect } from "../visual/glass/types";
import { getBackdropLuminanceRange } from "../visual/ambient/ambientController";
import { mountCursorHalo } from "../visual/lattice/cursor";
import { mountIconTips } from "../components/ui/iconTip";

export function useSystemAppearance(): { value: SystemAppearance; resolved: boolean } {
  const [state, setState] = useState<{ value: SystemAppearance; resolved: boolean }>({
    value: defaultSystemAppearance,
    resolved: !desktop,
  });
  useEffect(() => {
    let active = true;
    const fallbackTimer = setTimeout(() => {
      if (active) setState((current) => current.resolved ? current : { ...current, resolved: true });
    }, 1500);
    void command<SystemAppearance>("get_system_appearance")
      .then((value) => {
        if (active) setState((current) => ({ value: value ?? current.value, resolved: true }));
      })
      .catch(() => {
        if (active) setState((current) => ({ ...current, resolved: true }));
      });
    const disposer = events<SystemAppearance>("launcher://system-appearance", (value) => {
      if (active && value) setState({ value, resolved: true });
    });
    return () => {
      active = false;
      clearTimeout(fallbackTimer);
      void disposer.then((dispose) => dispose());
    };
  }, []);
  return state;
}

/** Name tips for icon-only controls, for every pointer and keyboard user. */
export function useIconTips() {
  useEffect(() => mountIconTips(document), []);
}

export function useCursorHalo(effects: string, reducedMotion: boolean, highContrast = false) {
  const haloRef = useRef<ReturnType<typeof mountCursorHalo>>(null);

  useEffect(() => {
    const root = document.documentElement;
    const fine = typeof window.matchMedia === "function"
      ? window.matchMedia("(any-pointer: fine)") : null;
    const dispose = () => {
      haloRef.current?.dispose();
      haloRef.current = null;
      delete root.dataset.cursorHalo;
    };
    const sync = () => {
      if (effects !== "full" || reducedMotion || highContrast || !fine?.matches) {
        dispose();
        return;
      }
      if (haloRef.current) return;
      const halo = mountCursorHalo(root);
      if (!halo) return;
      haloRef.current = halo;
      root.dataset.cursorHalo = "true";
    };
    sync();
    fine?.addEventListener?.("change", sync);
    return () => {
      fine?.removeEventListener?.("change", sync);
      dispose();
    };
  }, [effects, reducedMotion, highContrast]);
}

/** One low sound for a launch that failed and for a game that crashed, on any page. */
function useFailureSound() {
  const { notice, failedLaunch } = useLauncher();
  const crash = notice?.kind === "error" && (notice.code === "game.crashed" || notice.code === "game.exited") ? notice : null;
  useEffect(() => { if (failedLaunch) playSound("failed"); }, [failedLaunch]);
  useEffect(() => { if (crash) playSound("failed"); }, [crash]);
}

function VisualProviders({ children }: { children?: ReactNode }) {
  const { config } = useLauncher();
  const { effects, reducedMotion, reducedTransparency, highContrast, systemLocale } = useAppearance();
  const { tier } = useMotionTier();
  useCursorHalo(effects, reducedMotion, highContrast);
  useIconTips();
  useFailureSound();
  const pseudoLocale = import.meta.env.DEV && new URLSearchParams(window.location.search).has("stress-locale");
  const i18n = useMemo(
    () => createLauncherI18n(config.language, systemLocale, pseudoLocale),
    [config.language, systemLocale, pseudoLocale],
  );
  useEffect(() => {
    if (i18n.language) document.documentElement.lang = i18n.language;
  }, [i18n.language]);
  return (
    <I18nextProvider i18n={i18n}>
      <MotionConfig reducedMotion={tier === "none" ? "always" : "never"}>
      <OvertureProvider reducedMotion={reducedMotion} soundEnabled={config.soundEnabled}>
        <GlassProvider
          effects={effects}
          reducedMotion={reducedMotion}
          reducedTransparency={reducedTransparency}
          highContrast={highContrast}
          className="vx-app"
        >
          {children}
        </GlassProvider>
      </OvertureProvider>
      </MotionConfig>
    </I18nextProvider>
  );
}

function AppearanceBridge({ children }: { children?: ReactNode }) {
  const { config, bootstrapped } = useLauncher();
  const system = useSystemAppearance();
  return (
    <AppearanceProvider config={config} systemAppearance={system.value} resolved={system.resolved} bootstrapped={bootstrapped}>
      <VisualProviders>{children}</VisualProviders>
    </AppearanceProvider>
  );
}

// Text on glass is tinted against the worst backdrop under it: the ambient light,
// the world band and a custom background, as the colour pipeline reports them.
function ambientBackdropLuminance(rect: GlassRect) {
  const range = getBackdropLuminanceRange({ left: rect.x, top: rect.y, width: rect.width, height: rect.height });
  return { minLuminance: range.min, maxLuminance: range.max };
}

export function AppProviders({ children }: { children?: ReactNode }) {
  useEffect(() => {
    setBackdropLuminanceProvider(ambientBackdropLuminance);
    return () => setBackdropLuminanceProvider(null);
  }, []);
  return (
    <LauncherProvider>
      <AppearanceBridge>{children}</AppearanceBridge>
    </LauncherProvider>
  );
}
