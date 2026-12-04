export type GlassLevelName = "lens" | "bar" | "menu" | "sheet";
export type GlassDeprecatedVariant = "control" | "nav" | "toast" | "dialog";
export type GlassVariant = GlassLevelName | GlassDeprecatedVariant;
export type GlassFilterTier = "rgb" | "single" | "none";
export type GlassQuality = "lite" | "full";
export type GlassMode = GlassQuality | "fallback";

export interface GlassRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Live deformation published by a moving surface; bend values are in CSS pixels, the rest are unit ranges. */
export interface GlassOptics {
  bendX: number;
  bendY: number;
  pressure: number;
  energy: number;
  stretch?: number;
  heading?: number;
}
