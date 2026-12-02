export type SkinLightingPreset = "celadon" | "glaze" | "hearth";

export const SKIN_LIGHTING_ORDER: readonly SkinLightingPreset[] = [
  "celadon",
  "glaze",
  "hearth",
];

export interface SkinLightingSpec {
  readonly ambientHex: number;
  readonly ambientIntensity: number;
  readonly keyHex: number;
  readonly keyIntensity: number;
}

/** Three calibrated traditional-color studio lighting rigs without extra WebGL contexts. */
export const SKIN_LIGHTING_PRESETS: Record<SkinLightingPreset, SkinLightingSpec> = {
  celadon: {
    ambientHex: 0xc8dedc,
    ambientIntensity: 2.85,
    keyHex: 0xdff4ef,
    keyIntensity: 1.85,
  },
  glaze: {
    ambientHex: 0xb6c8e4,
    ambientIntensity: 2.75,
    keyHex: 0xd4e6ff,
    keyIntensity: 1.95,
  },
  hearth: {
    ambientHex: 0xead7c0,
    ambientIntensity: 2.8,
    keyHex: 0xffe1b8,
    keyIntensity: 2.05,
  },
};

export interface LightRigTarget {
  disposed?: boolean;
  globalLight?: {
    intensity: number;
    color?: { setHex?: (hex: number) => unknown };
  };
  cameraLight?: {
    intensity: number;
    color?: { setHex?: (hex: number) => unknown };
  };
  render?: () => void;
}

/** Applies a lighting rig to an active skinview3d viewer in one render pass. */
export function applySkinLighting(
  viewer: LightRigTarget | null | undefined,
  preset: SkinLightingPreset,
): boolean {
  if (!viewer || viewer.disposed) return false;
  const spec = SKIN_LIGHTING_PRESETS[preset];
  if (viewer.globalLight) {
    viewer.globalLight.color?.setHex?.(spec.ambientHex);
    viewer.globalLight.intensity = spec.ambientIntensity;
  }
  if (viewer.cameraLight) {
    viewer.cameraLight.color?.setHex?.(spec.keyHex);
    viewer.cameraLight.intensity = spec.keyIntensity;
  }
  viewer.render?.();
  return true;
}
