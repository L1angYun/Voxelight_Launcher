import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { CircleAlert, CircleCheck, Info, TriangleAlert, X } from "lucide-react";
import { Button, IconButton } from "./Button";
import { SizeGlide } from "./SizeGlide";
import { ICON } from "../../design/icons";
import { MOTION } from "../../design/motion";
import { GlassSurface } from "../../visual/glass/GlassSystem";
import { useGlassProviderAvailable } from "../../visual/glass/glassContext";
import { afterOverlayExit } from "../../app/modalPresence";
import { useMotionTier } from "../../design/useMotionTier";

export type ToastKind = "info" | "success" | "warning" | "error";
export interface ToastMessage {
  message: string;
  kind?: ToastKind;
  id?: string;
  /** Closed by the user or run out. */
  onDismiss?: () => void;
  /** Another notification took its place. */
  onReplace?: () => void;
  action?: { label: string; onClick: () => void };
}
interface ToastEntry extends ToastMessage { id: string; revision: number }
const TOAST_ICONS = { info: Info, success: CircleCheck, warning: TriangleAlert, error: CircleAlert } as const;
const empty = { notify: (_message: ToastMessage) => {}, dismiss: (_id?: string) => {} };
const ToastContext = createContext(empty);
export const useToast = () => useContext(ToastContext);
const layerEvent = "vx:dialog-layer";
export function notifyDialogLayer(dialog: HTMLDialogElement, open: boolean) {
  document.dispatchEvent(new CustomEvent(layerEvent, { detail: { dialog, open } }));
}

function Notification({ toast, present, dismissLabel, dismiss, onHold }: {
  toast: ToastEntry; present: boolean; dismissLabel: string; dismiss: (id?: string, revision?: number) => void;
  onHold: (held: boolean) => void;
}) {
  const hold = useRef({ pointer: false, focus: false });
  const held = (change: Partial<typeof hold.current>) => {
    Object.assign(hold.current, change);
    if (present) onHold(hold.current.pointer || hold.current.focus);
  };
  // A toast that leaves or moves to another layer takes its pointer and focus with it.
  useEffect(() => present ? () => onHold(false) : undefined, [onHold, present]);
  const glass = useGlassProviderAvailable();
  const kind = toast.kind ?? "info";
  const KindIcon = TOAST_ICONS[kind];
  // A revision to other text or another kind fades the new text and icon in. A
  // renewal of the same message keeps them, and a first message enters with the toast.
  const shownContent = `${kind}:${toast.message}`;
  const [shown, setShown] = useState({ content: shownContent, revised: false });
  if (shown.content !== shownContent) setShown({ content: shownContent, revised: true });
  const revised = shown.content !== shownContent || shown.revised || undefined;
  const className = `vx-toast vx-toast--${kind} vx-overlay-motion`;
  const attributes = {
    role: present ? kind === "error" ? "alert" : "status" : undefined,
    "aria-atomic": true,
    "aria-hidden": !present || undefined,
    inert: !present || undefined,
    "data-present": present,
    onPointerEnter: () => held({ pointer: true }),
    onPointerLeave: () => held({ pointer: false }),
    onFocus: () => held({ focus: true }),
    onBlur: () => held({ focus: false }),
  };
  const content = <>
    <span className="vx-toast__stripe" aria-hidden="true" />
    <SizeGlide axis="both" className="vx-toast__size" contentClassName="vx-toast__row">
      <span key={`icon:${shownContent}`} className="vx-toast__icon" aria-hidden="true" data-revised={revised}>
        <KindIcon size={ICON.md} /></span>
      <span key={`body:${shownContent}`} className="vx-toast__body" data-revised={revised}>{toast.message}</span>
      {toast.action ? <Button size="sm" variant="ghost" disabled={!present}
        onClick={() => { dismiss(toast.id, toast.revision); toast.action?.onClick(); }}>{toast.action.label}</Button> : null}
      <IconButton label={dismissLabel} icon={<X size={ICON.md} />} disabled={!present}
        onClick={() => dismiss(toast.id, toast.revision)} />
    </SizeGlide>
  </>;
  return glass
    ? <GlassSurface variant="toast" overlayRim className={className} {...attributes}>{content}</GlassSurface>
    : <div className={className} {...attributes}>{content}</div>;
}

export function ToastProvider({ children }: { children?: ReactNode }) {
  const { t } = useTranslation();
  const { tier } = useMotionTier();
  const [{ toast, leaving }, setToasts] = useState<{ toast: ToastEntry | null; leaving: ToastEntry | null }>({
    toast: null, leaving: null,
  });
  const [host, setHost] = useState<{ element: HTMLElement; id: number } | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const corner = useRef<HTMLDivElement>(null);
  const serial = useRef(0);
  const hostSerial = useRef(0);
  const hostIds = useRef(new WeakMap<HTMLElement, number>());
  const current = useRef(toast); current.current = toast;
  const notify = useCallback((next: ToastMessage) => {
    // Revisions renew the dwell timer; a logical notification keeps its DOM and focus.
    const revision = ++serial.current;
    const entry = { ...next, id: next.id ?? `toast-${revision}`, revision };
    const replaced = current.current;
    current.current = entry;
    if (replaced && replaced.id !== entry.id) replaced.onReplace?.();
    setToasts(previous => ({
      toast: entry,
      leaving: previous.toast && previous.toast.id !== entry.id ? previous.toast
        : previous.leaving?.id !== entry.id ? previous.leaving : null,
    }));
  }, []);
  const dismiss = useCallback((id?: string, revision?: number) => {
    const active = current.current;
    if ((id && active?.id !== id) || (revision !== undefined && active?.revision !== revision)) return;
    if (!active) return;
    current.current = null;
    setToasts({ toast: null, leaving: active });
    active.onDismiss?.();
  }, []);
  // Someone reading it or about to press its button keeps a notification; the
  // time it has left runs on afterwards.
  const [held, setHeld] = useState(false);
  const left = useRef({ revision: -1, ms: 0 });
  useEffect(() => {
    if (!toast) return;
    if (left.current.revision !== toast.revision) {
      left.current = { revision: toast.revision, ms: toast.kind === "error" ? MOTION.toast.errorDwellMs : MOTION.toast.dwellMs };
    }
    if (held) return;
    const started = Date.now();
    const timer = setTimeout(() => dismiss(toast.id, toast.revision), left.current.ms);
    return () => {
      clearTimeout(timer);
      left.current.ms = Math.max(MOTION.toast.resumeMs, left.current.ms - (Date.now() - started));
    };
  }, [dismiss, held, toast]);
  useLayoutEffect(() => {
    if (!leaving || !host) return;
    const departing = host.element.querySelector<HTMLElement>(".vx-toast[data-present='false']") ?? host.element;
    return afterOverlayExit(departing, () => {
      setToasts(previous => previous.leaving === leaving ? { ...previous, leaving: null } : previous);
    }, tier === "none" ? 0 : undefined);
  }, [host, leaving, tier]);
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
  const inDialog = host !== null && host.element !== root.current;
  // A dialog's glass would hold a fixed child inside its own box. In the top
  // layer the host stands in the window's corner and stays part of the dialog,
  // so its buttons work, and it rises above the dialog's own actions.
  useLayoutEffect(() => {
    const node = corner.current;
    if (!node || !host || !inDialog) return;
    if (node.showPopover && !node.matches(":popover-open")) node.showPopover();
    const place = () => {
      const actions = host.element.querySelector(".vx-dialog__footer, [data-dialog-actions]")?.getBoundingClientRect();
      const box = node.getBoundingClientRect();
      const lift = Number.parseFloat(node.style.getPropertyValue("--toast-lift")) || 0;
      const bottom = window.innerHeight - MOTION.toast.insetPx;
      const top = bottom - box.height;
      const meets = actions && box.height > 0 && box.left < actions.right && box.right > actions.left
        && top < actions.bottom && bottom > actions.top;
      const next = meets ? Math.ceil(bottom - actions.top + MOTION.toast.gapPx) : 0;
      if (next !== lift) node.style.setProperty("--toast-lift", `${next}px`);
    };
    place();
    const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(place);
    observer?.observe(host.element);
    observer?.observe(node);
    window.addEventListener("resize", place);
    return () => { observer?.disconnect(); window.removeEventListener("resize", place); };
  }, [host, inDialog]);
  return <ToastContext.Provider value={{ notify, dismiss }}>{children}<div ref={root} className="vx-toast-root" />
    {host ? createPortal(<div ref={corner} className="vx-toast-host" popover={inDialog ? "manual" : undefined} data-no-world-hover>
      {[leaving, toast].map(entry => entry ? <Notification key={`${host.id}:${entry.id}`} toast={entry}
        present={entry === toast} dismiss={dismiss} onHold={setHeld} dismissLabel={t("common:a11y.dismissNotification")} /> : null)}
    </div>, host.element) : null}
  </ToastContext.Provider>;
}
