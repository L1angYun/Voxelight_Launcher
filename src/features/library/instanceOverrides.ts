import type { Instance } from "../../lib/launcher";

/**
 * The launcher defaults an instance can override. Settings › Game lists the
 * instances with any of these; the instance Settings tab badges and resets the
 * same fields, so both surfaces read one predicate instead of drifting apart.
 */
export type InstanceOverride = "memory" | "java" | "window";

export const INSTANCE_OVERRIDES: readonly InstanceOverride[] = ["memory", "java", "window"];

/** Whether one inheritable group differs from the launcher default. */
export function instanceHasOverride(instance: Instance, override: InstanceOverride): boolean {
  if (override === "memory") {
    return instance.maxMemoryMb != null || instance.memoryMode != null || instance.minMemoryMb != null;
  }
  if (override === "java") {
    return Boolean(instance.javaPath || instance.jvmArguments);
  }
  return instance.screenWidth != null || instance.screenHeight != null;
}

/** The overridden groups in a stable display order. */
export function instanceOverrides(instance: Instance): InstanceOverride[] {
  return INSTANCE_OVERRIDES.filter((override) => instanceHasOverride(instance, override));
}

/** The number of groups the instance overrides, for the inheritance strip. */
export function instanceOverrideCount(instance: Instance): number {
  return instanceOverrides(instance).length;
}
