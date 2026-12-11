import { createContext, useContext, useId, useLayoutEffect, type RefObject } from "react";
import { resolveGlassLevel, type GlassLevelSpec } from "./levels";
import type { GlassMode, GlassVariant, GlassOptics } from "./types";

export interface RegisteredSurface {
  element: HTMLElement;
  variant: GlassVariant;
  level: GlassLevelSpec;
  active: boolean;
  syncOptics?: (optics?: GlassOptics) => void;
}

export interface RegisteredTintTarget {
  element: HTMLElement;
  level: GlassLevelSpec;
  overlay?: "rim" | "material";
}

export interface GlassContextValue {
  register: (id: string, surface: RegisteredSurface) => void;
  unregister: (id: string) => void;
  notifySurfaceResize: (id: string) => void;
  registerTintTarget: (id: string, target: RegisteredTintTarget) => void;
  unregisterTintTarget: (id: string) => void;
  syncSurfaceRim: (element: HTMLElement) => void;
  refractionEnabled: boolean;
  mode: GlassMode;
}

export const GlassContext = createContext<GlassContextValue | null>(null);
export const GlassThemeContext = createContext<"dark" | "light">("dark");

/**
 * Tint-only registration hook (e.g. for FloatingNav's frosted bar ::before layer,
 * without adding SVG refraction filters).
 */
export function useGlassTint(
  ref: RefObject<HTMLElement | null>,
  variant: GlassVariant = "bar",
  enabled = true,
  overlay?: RegisteredTintTarget["overlay"],
  portalTarget?: HTMLElement | null,
): void {
  const generatedId = useId();
  const targetId = `glass-tint-${generatedId}`;
  const context = useContext(GlassContext);
  const level = resolveGlassLevel(variant);

  useLayoutEffect(() => {
    const element = ref.current;
    if (!enabled || !element || !context) return;
    const target = { element, level, overlay };
    context.registerTintTarget(targetId, target);
    const observer =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(() => context.registerTintTarget(targetId, target));
    observer?.observe(element);
    return () => {
      observer?.disconnect();
      context.unregisterTintTarget(targetId);
    };
  }, [context, enabled, level, overlay, portalTarget, ref, targetId]);
}

/** Registers a shared overlay rim without creating a curvature filter. */
export function useOverlayGlass(
  ref: RefObject<HTMLElement | null>, variant: GlassVariant, open: boolean, material = false, portalTarget?: HTMLElement | null,
) {
  useGlassTint(ref, variant, open, material ? "material" : "rim", portalTarget);
}

/** Whether glass refracts now: full mode with full effects. Without a provider (tests) it does. */
export function useGlassRefraction() {
  return useContext(GlassContext)?.refractionEnabled ?? true;
}

export function useGlassProviderAvailable() {
  return useContext(GlassContext) !== null;
}
