import { createContext, forwardRef, useCallback, useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, motion, useIsPresent } from "motion/react";
import { useTranslation } from "react-i18next";
import { CircleAlert, CircleCheck, Info, TriangleAlert, X } from "lucide-react";
import { Button, IconButton } from "./Button";
import { ICON } from "../../design/icons";
import { motionDuration, MOTION, type MotionTier } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";

export type ToastKind = "info" | "success" | "warning" | "error";
export interface ToastMessage { message: string; kind?: ToastKind; id?: string; onDismiss?: () => void; action?: { label: string; onClick: () => void } }
interface ToastEntry extends ToastMessage { id: string; revision: number }
const TOAST_ICONS = { info: Info, success: CircleCheck, warning: TriangleAlert, error: CircleAlert } as const;
const empty = { notify: (_message: ToastMessage) => {}, dismiss: (_id?: string) => {} };
const ToastContext = createContext(empty);
export const useToast = () => useContext(ToastContext);
const layerEvent = "vx:dialog-layer";
export function notifyDialogLayer(dialog: HTMLDialogElement, open: boolean) {
  document.dispatchEvent(new CustomEvent(layerEvent, { detail: { dialog, open } }));
}

const Notification = forwardRef<HTMLDivElement, {
  toast: ToastEntry; tier: MotionTier; dismissLabel: string; dismiss: (id?: string, revision?: number) => void;
}>(function Notification({ toast, tier, dismissLabel, dismiss }, ref) {
  const present = useIsPresent();
  const kind = toast.kind ?? "info";
  const KindIcon = TOAST_ICONS[kind];
  return <motion.div ref={ref} className={`vx-toast vx-toast--${kind}`}
    role={present ? kind === "error" ? "alert" : "status" : undefined} aria-atomic="true"
    inert={!present || undefined} aria-hidden={!present || undefined}
    initial={{ opacity: 0, transform: tier === "full" ? `translateY(${MOTION.toast.offset}px)` : "none" }}
    animate={{ opacity: 1, transform: "none" }}
    exit={{ opacity: 0, transform: tier === "full" ? `translateY(${MOTION.toast.offset}px)` : "none",
      transition: { duration: motionDuration(tier, "exit"), ease: MOTION.easeExit } }}
    transition={{ duration: motionDuration(tier, "enter"), ease: MOTION.ease }}>
    <span className="vx-toast__icon" aria-hidden="true"><KindIcon size={ICON.md} /></span>
    <span className="vx-toast__body">{toast.message}</span>{toast.action ? <Button size="sm" variant="ghost" disabled={!present} onClick={() => { dismiss(toast.id, toast.revision); toast.action?.onClick(); }}>{toast.action.label}</Button> : null}<IconButton label={dismissLabel} icon={<X size={ICON.md} />} disabled={!present}
      onClick={() => dismiss(toast.id, toast.revision)} />
  </motion.div>;
});

export function ToastProvider({ children }: { children?: ReactNode }) {
  const { t } = useTranslation();
  const { tier } = useMotionTier();
  const [toast, setToast] = useState<ToastEntry | null>(null);
  const [host, setHost] = useState<{ element: HTMLElement; id: number } | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const serial = useRef(0);
  const hostSerial = useRef(0);
  const hostIds = useRef(new WeakMap<HTMLElement, number>());
  const current = useRef(toast); current.current = toast;
  const notify = useCallback((next: ToastMessage) => {
    // Revisions renew the dwell timer; a logical notification keeps its DOM and focus.
    const revision = ++serial.current;
    setToast({ ...next, id: next.id ?? `toast-${revision}`, revision });
  }, []);
  const dismiss = useCallback((id?: string, revision?: number) => {
    const active = current.current;
    if ((id && active?.id !== id) || (revision !== undefined && active?.revision !== revision)) return;
    setToast(null); active?.onDismiss?.();
  }, []);
  useEffect(() => {
    if (!toast) return;
    const timer = setTimeout(() => dismiss(toast.id, toast.revision), toast.kind === "error" ? MOTION.toast.errorDwellMs : MOTION.toast.dwellMs);
    return () => clearTimeout(timer);
  }, [dismiss, toast]);
  useLayoutEffect(() => {
    const layers: HTMLDialogElement[] = [...document.querySelectorAll<HTMLDialogElement>("dialog[open]")];
    const update = (event?: Event) => {
      if (event) {
        const { dialog, open } = (event as CustomEvent<{ dialog: HTMLDialogElement; open: boolean }>).detail;
        const index = layers.indexOf(dialog);
        if (index >= 0) layers.splice(index, 1);
        if (open) layers.push(dialog);
      }
      const element = layers.filter(dialog => dialog.isConnected && dialog.open).at(-1) ?? root.current;
      if (!element) return;
      let id = hostIds.current.get(element);
      if (id === undefined) { id = ++hostSerial.current; hostIds.current.set(element, id); }
      const next = { element, id };
      setHost(previous => previous?.element === element ? previous : next);
    };
    update(); document.addEventListener(layerEvent, update);
    return () => document.removeEventListener(layerEvent, update);
  }, []);
  return <ToastContext.Provider value={{ notify, dismiss }}>{children}<div ref={root} className="vx-toast-root" />
    {host ? createPortal(<div className="vx-toast-host" data-no-world-hover><AnimatePresence mode="popLayout" anchorX="right" anchorY="bottom">
      {toast ? <Notification key={`${host.id}:${toast.id}`} toast={toast} tier={tier} dismiss={dismiss}
        dismissLabel={t("common:a11y.dismissNotification")} /> : null}
    </AnimatePresence></div>, host.element) : null}
  </ToastContext.Provider>;
}
