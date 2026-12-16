// SPDX-License-Identifier: GPL-3.0-only
import type { TFunction } from "i18next";
import type { PatchedLwjgl } from "../../lib/launcher";

/** A crash notice's word that Voxelight's patched lwjgl.dll did not load. */
export interface PatchedLwjglFailure extends PatchedLwjgl {
  /** The instance keeps the original file from now on. */
  persisted: boolean;
}

export function patchedLwjglFailure(notice: { params?: Record<string, unknown> } | null | undefined): PatchedLwjglFailure | undefined {
  const value = notice?.params?.patchedLwjgl;
  if (!value || typeof value !== "object") return undefined;
  const { version, sha256, persisted } = value as Record<string, unknown>;
  if (typeof version !== "string" || typeof sha256 !== "string") return undefined;
  return { version, sha256, persisted: persisted === true };
}

/**
 * The crash text for a failed load, in place of the generic one: it keeps the
 * exit code and promises a saved change only when the launcher saved one.
 */
export function patchedLwjglFailureText(failure: PatchedLwjglFailure, params: Record<string, unknown> | undefined, t: TFunction): string {
  const name = typeof params?.name === "string" && params.name ? params.name : undefined;
  const raw = params?.code;
  const code = typeof raw === "number" || (typeof raw === "string" && raw) ? raw : "—";
  if (name) {
    return failure.persisted
      ? t("shell:patchedLwjgl.failedKept", { name, code })
      : t("shell:patchedLwjgl.failedNotKept", { name, code });
  }
  return failure.persisted
    ? t("shell:patchedLwjgl.failedKeptUnnamed", { code })
    : t("shell:patchedLwjgl.failedNotKeptUnnamed", { code });
}
