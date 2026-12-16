// SPDX-License-Identifier: GPL-3.0-only
import { useTranslation } from "react-i18next";
import { Button } from "../../components/ui/Button";
import { Dialog } from "../../components/ui/Dialog";
import { ExternalLink } from "../../components/ui/ExternalLink";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { Notice } from "../../components/ui/Notice";
import type { PatchedLwjglInfo } from "../../lib/launcher";

/**
 * What the patched lwjgl.dll is, for a player rather than a developer: the
 * crash it avoids, what Voxelight changes and does not, that the build is
 * unofficial, the versions it covers, where its files and source are, and what
 * turning it off does. The versions, folder and hashes come from the launcher.
 */
export function PatchedLwjglDialog({ open, onOpenChange, info, failed, onRetry }: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  info: PatchedLwjglInfo | null;
  failed: boolean;
  onRetry: () => void;
}) {
  const { t } = useTranslation();
  const minecraft = (versions: string[]) => versions.length > 1
    ? t("settings:patchedLwjgl.minecraftRange", { first: versions[0], last: versions[versions.length - 1] })
    : versions.length === 1 ? t("settings:patchedLwjgl.minecraftOne", { version: versions[0] }) : null;
  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      className="vx-lwjgl-dialog"
      title={t("settings:patchedLwjgl.title")}
      description={t("settings:patchedLwjgl.lead")}
      closeLabel={t("common:actions.close")}
      footer={<Button variant="ghost" onClick={() => onOpenChange(false)}>{t("common:actions.close")}</Button>}
    >
      <div className="vx-lwjgl-dialog__flow">
        <section className="vx-lwjgl-dialog__section">
          <h3>{t("settings:patchedLwjgl.problemTitle")}</h3>
          <p>{t("settings:patchedLwjgl.problem")}</p>
        </section>
        <section className="vx-lwjgl-dialog__section">
          <h3>{t("settings:patchedLwjgl.fixTitle")}</h3>
          <p>{t("settings:patchedLwjgl.fix")}</p>
        </section>
        <section className="vx-lwjgl-dialog__section">
          <h3>{t("settings:patchedLwjgl.unofficialTitle")}</h3>
          <p>{t("settings:patchedLwjgl.unofficial")}</p>
        </section>
        <section className="vx-lwjgl-dialog__section" aria-busy={!info && !failed}>
          <h3>{t("settings:patchedLwjgl.versionsTitle")}</h3>
          {info ? (
            <>
              <p>{t("settings:patchedLwjgl.versionsNote")}</p>
              <dl className="vx-lwjgl-dialog__versions">
                {info.versions.map(build => (
                  <div key={build.version}>
                    <dt>{t("settings:patchedLwjgl.version", { version: build.version })}</dt>
                    <dd>{minecraft(build.minecraft)}</dd>
                    <dd className="vx-lwjgl-dialog__hash">{build.patchedSha256}</dd>
                  </div>
                ))}
              </dl>
            </>
          ) : failed ? (
            <Notice tone="danger" actions={<Button size="sm" variant="secondary" onClick={onRetry}>{t("common:actions.retry")}</Button>}>
              {t("settings:patchedLwjgl.versionsFailed")}
            </Notice>
          ) : (
            <LoadingStatus active>{t("settings:patchedLwjgl.versionsLoading")}</LoadingStatus>
          )}
        </section>
        <section className="vx-lwjgl-dialog__section">
          <h3>{t("settings:patchedLwjgl.filesTitle")}</h3>
          <p>{t("settings:patchedLwjgl.files")}</p>
          {info ? <p className="vx-lwjgl-dialog__path">{info.dataFolder}</p> : null}
          {info ? <p><ExternalLink url={info.sourceUrl}>{t("settings:patchedLwjgl.source")}</ExternalLink></p> : null}
          <p>{t("settings:patchedLwjgl.license")}</p>
        </section>
        <section className="vx-lwjgl-dialog__section">
          <h3>{t("settings:patchedLwjgl.offTitle")}</h3>
          <p>{t("settings:patchedLwjgl.off", { setting: t("settings:fields.usePatchedLwjgl") })}</p>
          <p>{t("settings:patchedLwjgl.failures")}</p>
        </section>
      </div>
    </Dialog>
  );
}
