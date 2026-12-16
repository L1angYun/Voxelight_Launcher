// SPDX-License-Identifier: GPL-3.0-only
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { useEverOpened } from "../../components/ui/useEverOpened";
import { command, type PatchedLwjgl, type PatchedLwjglInfo } from "../../lib/launcher";
import { cn } from "../../lib/utils";
import { PatchedLwjglDialog } from "./PatchedLwjglDialog";
import "./lwjgl.css";

/** The one-time note that a start used Voxelight's patched lwjgl.dll. */
export interface PatchedLwjglFirstUse extends PatchedLwjgl {
  gameId: string;
  instanceId?: string;
  name: string;
  /** Where the note showed: a toast, or Home's card for the instance in the dock. */
  shown?: "toast" | "page";
}

export interface PatchedLwjglContextValue {
  /** Opens the explanation of the patched lwjgl.dll. */
  openInfo(): void;
  firstUse: PatchedLwjglFirstUse | null;
  /** The note is on screen. The first call records it, so it never shows again. */
  markShown(where: "toast" | "page"): void;
  closeFirstUse(): void;
}

const inactive: PatchedLwjglContextValue = {
  openInfo: () => {},
  firstUse: null,
  markShown: () => {},
  closeFirstUse: () => {},
};

const PatchedLwjglContext = createContext<PatchedLwjglContextValue>(inactive);

export const usePatchedLwjgl = () => useContext(PatchedLwjglContext);

export const PATCHED_LWJGL_TOAST = "patched-lwjgl";

export function PatchedLwjglProvider({ children }: { children?: ReactNode }) {
  const { bootstrapped, config, data, running, markPatchedLwjglNoticeShown } = useLauncher();
  const [open, setOpen] = useState(false);
  const mounted = useEverOpened(open);
  const [info, setInfo] = useState<PatchedLwjglInfo | null>(null);
  const [failed, setFailed] = useState(false);
  const loading = useRef(false);
  const [firstUse, setFirstUse] = useState<PatchedLwjglFirstUse | null>(null);
  const claimed = useRef(false);
  const recorded = useRef(false);

  const loadInfo = useCallback(() => {
    if (loading.current) return;
    loading.current = true;
    setFailed(false);
    void command<PatchedLwjglInfo>("get_patched_lwjgl_info")
      .then(setInfo, () => setFailed(true))
      .finally(() => { loading.current = false; });
  }, []);

  const openInfo = useCallback(() => {
    setOpen(true);
    if (!info) loadInfo();
  }, [info, loadInfo]);

  // The first start that uses the patched file, once: the saved flag ends it
  // for good, and this session never claims a second game.
  const noticeShown = config.patchedLwjglNoticeShown || data.config.patchedLwjglNoticeShown;
  useEffect(() => {
    if (claimed.current || !bootstrapped || noticeShown) return;
    const game = running.find(item => item.patchedLwjgl);
    if (!game?.patchedLwjgl) return;
    claimed.current = true;
    const instance = data.instances.find(item => item.id === game.instanceId);
    setFirstUse({
      gameId: game.gameId,
      instanceId: game.instanceId ?? undefined,
      name: instance?.name ?? game.versionId,
      version: game.patchedLwjgl.version,
      sha256: game.patchedLwjgl.sha256,
    });
  }, [bootstrapped, data.instances, noticeShown, running]);

  // The note is about this run, so it leaves with the game.
  useEffect(() => {
    if (firstUse && !running.some(game => game.gameId === firstUse.gameId)) setFirstUse(null);
  }, [firstUse, running]);

  const markShown = useCallback((where: "toast" | "page") => {
    setFirstUse(current => current && !current.shown ? { ...current, shown: where } : current);
    if (recorded.current) return;
    recorded.current = true;
    // A failed save only means the note may come back after a restart.
    void markPatchedLwjglNoticeShown?.().catch(() => {});
  }, [markPatchedLwjglNoticeShown]);

  const closeFirstUse = useCallback(() => setFirstUse(null), []);

  const value = useMemo<PatchedLwjglContextValue>(
    () => ({ openInfo, firstUse, markShown, closeFirstUse }),
    [openInfo, firstUse, markShown, closeFirstUse],
  );

  return (
    <PatchedLwjglContext.Provider value={value}>
      {children}
      {mounted ? (
        <PatchedLwjglDialog open={open} onOpenChange={setOpen} info={info} failed={failed} onRetry={loadInfo} />
      ) : null}
    </PatchedLwjglContext.Provider>
  );
}

/** "Learn more" in running text: it opens the explanation of the patched lwjgl.dll. */
export function PatchedLwjglLearnMore({ className }: { className?: string }) {
  const { t } = useTranslation();
  const { openInfo } = usePatchedLwjgl();
  return (
    <button type="button" className={cn("vx-learn-more", className)} aria-haspopup="dialog" onClick={openInfo}>
      {t("settings:patchedLwjgl.learnMore")}
    </button>
  );
}
