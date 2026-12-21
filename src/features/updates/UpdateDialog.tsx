import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Download, ExternalLink as OpenIcon, X } from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Button } from "../../components/ui/Button";
import { Dialog } from "../../components/ui/Dialog";
import { ErrorBanner } from "../../components/ui/ErrorSurface";
import { MarkdownText } from "../../components/ui/MarkdownText";
import { SizeGlide } from "../../components/ui/SizeGlide";
import { LatticeProgress } from "../../visual/lattice/LatticeProgress";
import { formatBytes } from "../../i18n/format";
import { localizedErrorParams } from "../../lib/errorReasons";
import { useLauncherUpdates, type UpdateView } from "./LauncherUpdates";
import "./update-dialog.css";

/**
 * The startup offer for a newer release. It stays open while the existing
 * launcher update flow downloads and verifies the installer, so progress and
 * failures remain in the same place the update started.
 */
export function UpdateDialog({
  open,
  view,
  onOpenChange,
}: {
  open: boolean;
  view: UpdateView;
  onOpenChange: (open: boolean) => void;
}) {
  const { t, i18n } = useTranslation();
  const { result, status, progress, installing, install, cancel, dismissNotice } = useLauncherUpdates();
  const [openFailed, setOpenFailed] = useState(false);

  const installerBytes = view.installerSize;
  const installerSize = installerBytes ? formatBytes(installerBytes, i18n.language) : null;
  const failure = status.key === "blocked" || status.key === "downloadFailed" || status.key === "installFailed"
    ? status
    : null;
  const canRetry = Boolean(
    failure
    && result
    && result.status === "newer"
    && result.installerSize
    && failure.error.code !== "update.sourceChanged"
    && failure.error.code !== "update.notOffered",
  );
  const progressText = status.key === "downloading"
    ? t("settings:updates.status.downloading", { percent: Math.round(progress * 100) })
    : status.key === "preparing"
      ? t("settings:updates.status.preparing")
      : "";

  function failureText() {
    if (!failure) return "";
    const key = [`settings:errors.${failure.error.code}`, `shell:errors.${failure.error.code}`]
      .find((candidate) => i18n.exists(candidate));
    if (key) return t(key, localizedErrorParams(failure.error.code, failure.error.params, t));
    return t(`settings:updates.status.${failure.key === "blocked" ? "installFailed" : failure.key}`);
  }

  function close() {
    // A download or hand-off owns the dialog until it ends; Cancel is its way out.
    if (installing) return;
    onOpenChange(false);
    dismissNotice();
  }

  async function openRelease() {
    setOpenFailed(false);
    try {
      await openUrl(view.releaseUrl);
    } catch {
      setOpenFailed(true);
    }
  }

  let footer: ReactNode;
  if (installing) {
    footer = status.key === "downloading" ? (
      <Button variant="ghost" icon={<X size={15} />} onClick={cancel}>{t("settings:updates.cancel")}</Button>
    ) : undefined;
  } else {
    footer = (
      <>
        <Button variant="ghost" icon={<OpenIcon size={15} />} onClick={() => void openRelease()}>
          {t("settings:updates.dialog.viewOnWeb")}
        </Button>
        <Button variant="secondary" onClick={close}>{t("settings:updates.dialog.later")}</Button>
        {failure ? null : (
          <Button variant="primary" icon={<Download size={15} />} onClick={() => void install()}>
            {t("settings:updates.dialog.install")}
          </Button>
        )}
      </>
    );
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => { if (!next) close(); }}
      title={t("settings:updates.dialog.title", { version: view.latestVersion })}
      className="vx-update-dialog"
      glide={false}
      footer={footer}
    >
      {/* Only the status area glides. The notes take the space left on each frame. */}
      <SizeGlide contentClassName="vx-update-dialog__details">
        <div className="vx-update-dialog__meta">
          <div className="vx-update-dialog__versions">
            <p>{t("settings:updates.dialog.versions", {
              current: view.currentVersion,
              latest: view.latestVersion,
            })}</p>
            {view.prerelease ? <span className="vx-update-dialog__badge">{t("settings:updates.dialog.prerelease")}</span> : null}
          </div>
          {installerSize ? (
            <p className="vx-update-dialog__size">{t("settings:updates.dialog.size", { size: installerSize })}</p>
          ) : null}
        </div>

        {installing ? (
          <div className="vx-update-dialog__progress">
            <LatticeProgress
              completed={Math.round(progress * 100)}
              total={100}
              unit="items"
              status={status.key === "preparing" ? "unknown" : "active"}
              label={t("settings:updates.progress")}
            />
            <p className="vx-update-dialog__status" role="status">{progressText}</p>
          </div>
        ) : null}

        {failure ? (
          <ErrorBanner
            message={failureText()}
            actions={canRetry ? (
              <Button size="sm" onClick={() => void install()}>{t("settings:updates.retryInstall")}</Button>
            ) : undefined}
          />
        ) : null}

        {!installing && status.key === "cancelled" ? (
          <p className="vx-update-dialog__status" role="status">{t("settings:updates.status.cancelled")}</p>
        ) : null}
        {openFailed ? <p className="vx-update-dialog__error" role="alert">{t("settings:updates.openFailed")}</p> : null}
      </SizeGlide>

      {view.notes ? (
        <div className="vx-update-dialog__notes">
          <p className="vx-update-dialog__notes-label">{t("settings:updates.notes", { version: view.latestVersion })}</p>
          <section
            className="vx-update-dialog__notes-well"
            tabIndex={0}
            aria-label={t("settings:updates.notes", { version: view.latestVersion })}
          >
            <MarkdownText text={view.notes} headingLevel={2} />
          </section>
        </div>
      ) : null}
    </Dialog>
  );
}
