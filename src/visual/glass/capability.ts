import type { GlassMode, GlassQuality } from "./types";

export interface WorldCapabilitySource {
  isWebgl2Available?: () => boolean;
  isContextLost?: () => boolean;
  subscribe?: (listener: () => void) => () => void;
}

let cachedWebgl2Support: boolean | null = null;
let worldCapabilitySource: WorldCapabilitySource | null = null;

export function setWorldCapabilitySource(source: WorldCapabilitySource | null): void {
  worldCapabilitySource = source;
}

export function resetGlassCapabilityCache(): void {
  cachedWebgl2Support = null;
}

export function resolveGlassMode({
  webgl2,
  effects,
  reducedTransparency = false,
  highContrast = false,
  contextLost = false,
}: {
  webgl2: boolean;
  effects: GlassQuality;
  reducedTransparency?: boolean;
  highContrast?: boolean;
  contextLost?: boolean;
}): GlassMode {
  if (!webgl2 || reducedTransparency || highContrast || contextLost) return "fallback";
  return effects;
}

function probeHardwareWebgl2(): boolean {
  if (typeof document === "undefined") return false;
  let canvas: HTMLCanvasElement;
  try {
    canvas = document.createElement("canvas");
    canvas.width = 1;
    canvas.height = 1;
  } catch {
    return false;
  }
  let gl: WebGL2RenderingContext | null = null;
  try {
    gl = canvas.getContext("webgl2", { failIfMajorPerformanceCaveat: true });
  } catch {
    gl = null;
  }
  if (!gl) return false;
  try {
    gl.getExtension("WEBGL_lose_context")?.loseContext();
  } catch {
    // Some headless drivers omit WEBGL_lose_context; let the unreferenced context GC.
  }
  return true;
}

/**
 * Probe WebGL2 hardware capability with a single off-DOM context that is
 * immediately released via WEBGL_lose_context, keeping zero persistent glass canvases.
 */
export async function probeGlassCapability(
  effects: GlassQuality = "full",
  options: {
    reducedTransparency?: boolean;
    highContrast?: boolean;
    contextLost?: boolean;
    force?: boolean;
  } = {},
): Promise<GlassMode> {
  const {
    reducedTransparency = false,
    highContrast = false,
    contextLost = worldCapabilitySource?.isContextLost?.() ?? false,
    force = false,
  } = options;

  if (reducedTransparency || highContrast || contextLost) {
    return "fallback";
  }
  if (effects === "lite") {
    return "lite";
  }

  if (worldCapabilitySource?.isWebgl2Available && !force) {
    cachedWebgl2Support = worldCapabilitySource.isWebgl2Available();
  } else if (cachedWebgl2Support === null || force) {
    cachedWebgl2Support = probeHardwareWebgl2();
  }

  return resolveGlassMode({
    webgl2: cachedWebgl2Support,
    effects,
    reducedTransparency,
    highContrast,
    contextLost,
  });
}

export function getCachedGlassWebgl2Support(): boolean | null {
  return cachedWebgl2Support;
}

export interface GlassCapabilitySubscription {
  update: (next: {
    effects: GlassQuality;
    reducedTransparency?: boolean;
    highContrast?: boolean;
  }) => void;
  dispose: () => void;
}

export function subscribeGlassCapability({
  effects,
  reducedTransparency = false,
  highContrast = false,
  onModeChange,
}: {
  effects: GlassQuality;
  reducedTransparency?: boolean;
  highContrast?: boolean;
  onModeChange: (mode: GlassMode) => void;
}): GlassCapabilitySubscription {
  let disposed = false;
  let currentEffects = effects;
  let currentReducedTransparency = reducedTransparency;
  let currentHighContrast = highContrast;
  let worldContextLost = worldCapabilitySource?.isContextLost?.() ?? false;
  let lastEmitted: GlassMode | null = null;
  let worldCanvas: HTMLCanvasElement | null = null;

  const emit = (next: GlassMode) => {
    if (disposed || next === lastEmitted) return;
    lastEmitted = next;
    onModeChange(next);
  };

  const evaluate = () => {
    if (disposed) return;
    const lost = worldContextLost || (worldCapabilitySource?.isContextLost?.() ?? false);
    if (currentReducedTransparency || currentHighContrast || lost) {
      emit("fallback");
      return;
    }
    if (currentEffects === "lite") {
      emit("lite");
      return;
    }
    if (cachedWebgl2Support !== null) {
      emit(resolveGlassMode({
        webgl2: cachedWebgl2Support,
        effects: currentEffects,
        reducedTransparency: currentReducedTransparency,
        highContrast: currentHighContrast,
        contextLost: lost,
      }));
      return;
    }
    void probeGlassCapability(currentEffects, {
      reducedTransparency: currentReducedTransparency,
      highContrast: currentHighContrast,
      contextLost: lost,
    }).then((mode) => {
      if (!disposed) emit(mode);
    });
  };

  const onWorldLost = () => {
    worldContextLost = true;
    evaluate();
  };
  const onWorldRestored = () => {
    worldContextLost = false;
    evaluate();
  };

  const bindWorldCanvas = () => {
    if (typeof document === "undefined") return;
    const candidate = document.querySelector<HTMLCanvasElement>(".world-scene__canvas");
    if (candidate === worldCanvas) return;
    if (worldCanvas) {
      worldCanvas.removeEventListener("webglcontextlost", onWorldLost);
      worldCanvas.removeEventListener("webglcontextrestored", onWorldRestored);
    }
    worldCanvas = candidate;
    if (worldCanvas) {
      worldCanvas.addEventListener("webglcontextlost", onWorldLost);
      worldCanvas.addEventListener("webglcontextrestored", onWorldRestored);
    }
  };

  const unsubscribeWorldSource = worldCapabilitySource?.subscribe?.(() => {
    worldContextLost = worldCapabilitySource?.isContextLost?.() ?? false;
    evaluate();
  });

  bindWorldCanvas();
  evaluate();

  return {
    update(next) {
      currentEffects = next.effects;
      currentReducedTransparency = next.reducedTransparency ?? false;
      currentHighContrast = next.highContrast ?? false;
      bindWorldCanvas();
      evaluate();
    },
    dispose() {
      disposed = true;
      unsubscribeWorldSource?.();
      if (worldCanvas) {
        worldCanvas.removeEventListener("webglcontextlost", onWorldLost);
        worldCanvas.removeEventListener("webglcontextrestored", onWorldRestored);
        worldCanvas = null;
      }
    },
  };
}
