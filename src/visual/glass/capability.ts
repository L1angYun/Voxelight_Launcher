import type { GlassMode, GlassQuality } from "./types";

export interface WorldCapabilitySource {
  isWebgl2Available?: () => boolean;
  isContextLost?: () => boolean;
  subscribe?: (listener: () => void) => () => void;
}

let cachedWebgl2Support: boolean | null = null;
let worldCapabilitySource: WorldCapabilitySource | null = null;
const sourceListeners = new Set<() => void>();

export function setWorldCapabilitySource(source: WorldCapabilitySource | null): void {
  worldCapabilitySource = source;
  // Subscriptions may be created before the world publishes its first
  // capability (the glass provider mounts first). Rebind them when the source
  // appears or disappears so store transitions are never missed.
  for (const listener of [...sourceListeners]) listener();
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

  const emit = (next: GlassMode) => {
    if (disposed || next === lastEmitted) return;
    lastEmitted = next;
    onModeChange(next);
  };

  const evaluate = () => {
    if (disposed) return;
    // The document events and the world capability store publish the same
    // transition. The latest signal wins: a restored world canvas means the
    // glass can return to its quality even when the store has not caught up
    // yet (and vice versa when the world reports a terminal loss).
    const lost = worldContextLost;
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

  // The world canvas is created (and replaced) after the provider mounts, and context events do not
  // bubble, so listen on the document in the capture phase instead of binding one canvas element.
  const isWorldCanvas = (event: Event) =>
    event.target instanceof HTMLCanvasElement && event.target.classList.contains("world-scene__canvas");
  const onWorldLost = (event: Event) => {
    if (!isWorldCanvas(event)) return;
    worldContextLost = true;
    evaluate();
  };
  const onWorldRestored = (event: Event) => {
    if (!isWorldCanvas(event)) return;
    worldContextLost = false;
    evaluate();
  };
  if (typeof document !== "undefined") {
    document.addEventListener("webglcontextlost", onWorldLost, true);
    document.addEventListener("webglcontextrestored", onWorldRestored, true);
  }

  let unsubscribeWorldSource: (() => void) | null = null;
  const onWorldSource = () => {
    worldContextLost = worldCapabilitySource?.isContextLost?.() ?? false;
    evaluate();
  };
  const bindWorldSource = () => {
    unsubscribeWorldSource?.();
    unsubscribeWorldSource = worldCapabilitySource?.subscribe?.(onWorldSource) ?? null;
    if (worldCapabilitySource?.isContextLost) worldContextLost = worldCapabilitySource.isContextLost();
  };
  const onSourceChange = () => {
    if (disposed) return;
    bindWorldSource();
    evaluate();
  };
  sourceListeners.add(onSourceChange);
  bindWorldSource();

  evaluate();

  return {
    update(next) {
      currentEffects = next.effects;
      currentReducedTransparency = next.reducedTransparency ?? false;
      currentHighContrast = next.highContrast ?? false;
      evaluate();
    },
    dispose() {
      disposed = true;
      sourceListeners.delete(onSourceChange);
      unsubscribeWorldSource?.();
      if (typeof document !== "undefined") {
        document.removeEventListener("webglcontextlost", onWorldLost, true);
        document.removeEventListener("webglcontextrestored", onWorldRestored, true);
      }
    },
  };
}
