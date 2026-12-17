// SPDX-License-Identifier: GPL-3.0-only
import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { noticePlacement } from "../../app/noticePolicy";
import { useToast } from "../../components/ui/ToastProvider";
import { PATCHED_LWJGL_TOAST, usePatchedLwjgl } from "./PatchedLwjgl";

/**
 * Places the first-use note: Home's dock card shows it for the instance in the
 * dock while Home is the page, and a toast shows it everywhere else. The
 * game's own launch toast gives way to it (the note names the game). The page
 * decides, not Home itself, so a start that ends while Home is leaving still
 * gets its toast.
 */
export function PatchedLwjglNoticeBridge({ introActive, page, homeInstanceId }: {
  introActive: boolean; page: string; homeInstanceId?: string;
}) {
  const { t } = useTranslation();
  const { notify } = useToast();
  const { notice } = useLauncher();
  const { firstUse, markShown, closeFirstUse, openInfo } = usePatchedLwjgl();
  useEffect(() => {
    if (!firstUse || firstUse.shown) return;
    const crashOnCard = notice?.code === "game.crashed" && notice.params?.instanceId === homeInstanceId;
    if (!crashOnCard && noticePlacement("game.patchedLwjgl", { instanceId: firstUse.instanceId }, { page, homeInstanceId }) === "page") {
      markShown("page");
      return;
    }
    if (introActive) return;
    notify({
      id: PATCHED_LWJGL_TOAST,
      kind: "info",
      message: firstUse.name
        ? t("shell:patchedLwjgl.startedNamed", { name: firstUse.name })
        : t("shell:patchedLwjgl.started"),
      action: { label: t("settings:patchedLwjgl.learnMore"), onClick: openInfo },
      onDismiss: closeFirstUse,
      onReplace: closeFirstUse,
    });
    markShown("toast");
  }, [closeFirstUse, firstUse, homeInstanceId, introActive, markShown, notice, notify, openInfo, page, t]);
  return null;
}
