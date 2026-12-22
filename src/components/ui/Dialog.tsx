import { useCallback, useEffect, useId, useLayoutEffect, useRef, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import { IconButton } from "./Button";
import { Notice } from "./Notice";
import { Collapse } from "./Collapse";
import { SizeGlide } from "./SizeGlide";
import { setDialogPresence } from "../../app/modalPresence";
import { useOverlayGlass } from "../../visual/glass/glassContext";
import { sheet } from "../../visual/glass/levels";
import { cn } from "../../lib/utils";
import { notifyDialogLayer } from "./ToastProvider";
import { focusOrder } from "./focusOrder";
import { SelectionProjectionContext } from "./SelectionMark";

// Controls where Enter edits, opens a choice or re-selects the current tab.
// Plain buttons are left out: Enter on them runs their action.
const DIALOG_INPUT_CONTROLS = [
  "input:not([type='button']):not([type='submit']):not([type='reset']):not([type='image'])",
  "select", "textarea", "[contenteditable='true']",
  "[role='combobox']", "[role='searchbox']", "[role='tab']", "[role='radio']", "[role='slider']", "[role='spinbutton']",
].join(", ");

// A blank line in a description starts a new paragraph, as the native confirm
// showed it. HTML would otherwise fold the break into a single space.
function descriptionParagraphs(description?: string): string[] {
  if (!description) return [];
  const parts = description.split(/\r?\n\s*\n/).map(part => part.trim()).filter(Boolean);
  return parts.length > 1 ? parts : [description];
}

export interface DialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: string;
  closeLabel?: string;
  children?: ReactNode;
  footer?: ReactNode;
  error?: ReactNode;
  className?: string;
  /** Controls that belong to the whole dialog, such as a mode switch; they sit
      in the header row before the close button. */
  headerActions?: ReactNode;
  /** A mark before the title, such as a feature's own symbol. */
  titleIcon?: ReactNode;
  /** The dialog follows its content's height. Off for a dialog of a fixed size whose
      body lays out its own columns (the assistant, the palette, the create dialog). */
  glide?: boolean;
  /** Put the glass sheet, border and shadow on one child surface so a feature can
      glide that sheet inside the transparent top-layer dialog box. */
  surfaceClassName?: string;
  /** Decorative layers inside the top-layer dialog box, such as a frame drawn
      over a sheet that is being clipped during a glide. */
  dialogLayers?: ReactNode;
  /** Gives a feature access to the native dialog element, e.g. to glide its own sheet. */
  dialogRef?: { current: HTMLDialogElement | null };
}

export function Dialog({
  open,
  onOpenChange,
  title,
  description,
  closeLabel,
  children,
  footer,
  error,
  className,
  headerActions,
  titleIcon,
  glide = true,
  surfaceClassName,
  dialogLayers,
  dialogRef,
}: DialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const { t } = useTranslation();
  // A dialog is sheet glass: its frost tint adapts within the sheet range.
  useOverlayGlass(ref, "sheet", open, true);
  const previousFocus = useRef<HTMLElement | null>(null);
  const titleId = useId();
  const descriptionId = useId();
  const paragraphs = descriptionParagraphs(description);
  // Every paragraph stays in the accessible description, in reading order.
  const paragraphIds = paragraphs.map((_, index) => paragraphs.length === 1 ? descriptionId : `${descriptionId}-${index}`);

  const focusFirst = useCallback((dialog: HTMLDialogElement) => {
    const items = focusOrder(dialog);
    // An explicit opt-in wins. Otherwise only an input control may take the
    // first focus, because Enter there types or opens a choice instead of
    // running a body action. A dialog without one starts on its heading so a
    // screen reader announces the title first; the close button follows in
    // the Tab order, and Enter right after opening never fires an action.
    const preferred = items.find(element => element.hasAttribute("data-dialog-autofocus"))
      ?? items.find(element => element.matches(DIALOG_INPUT_CONTROLS))
      ?? dialog.querySelector<HTMLElement>(".vx-dialog__header h2")
      ?? items.find(element => element.hasAttribute("data-dialog-close"))
      ?? dialog;
    preferred.focus();
  }, []);

  const wasOpenRef = useRef(false);

  useLayoutEffect(() => {
    if (!dialogRef) return;
    dialogRef.current = ref.current;
    return () => { dialogRef.current = null; };
  }, [dialogRef]);

  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (open && !dialog.open) {
      wasOpenRef.current = true;
      previousFocus.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      if (typeof dialog.showModal === "function") dialog.showModal();
      else dialog.setAttribute("open", "");
      setDialogPresence(dialog, true);
      notifyDialogLayer(dialog, true);
      focusFirst(dialog);
      return;
    }
    if (!open && dialog.open) {
      wasOpenRef.current = false;
      if (typeof dialog.close === "function") dialog.close();
      else {
        dialog.removeAttribute("open");
        dialog.dispatchEvent(new Event("close"));
      }
      // The close event is queued and can come late on a busy page. Until then
      // a key pressed right after closing would land in this dialog's field.
      const active = document.activeElement;
      if (active instanceof HTMLElement && dialog.contains(active)) {
        const back = previousFocus.current;
        if (back?.isConnected && back !== document.body) back.focus();
        if (dialog.contains(document.activeElement)) active.blur();
      }
      setDialogPresence(dialog, false);
      notifyDialogLayer(dialog, false);
    }
  }, [focusFirst, open]);

  useEffect(() => {
    const dialog = ref.current;
    return () => {
      if (dialog && (wasOpenRef.current || dialog.open)) {
        wasOpenRef.current = false;
        setDialogPresence(dialog, false, true);
        notifyDialogLayer(dialog, false);
      }
      if (dialog?.open && typeof dialog.close === "function") dialog.close();
      if (previousFocus.current?.isConnected) previousFocus.current.focus();
    };
  }, []);

  function handleBackdropPointerDown(event: React.PointerEvent<HTMLDialogElement>) {
    const dialog = ref.current;
    if (!open || !dialog || event.button !== 0 || event.target !== event.currentTarget) return;
    // A click on the dialog's own box is content (padding included); only a
    // press outside its bounds is the light-dismiss surface. Native modal
    // light dismiss waits for the click, so handle the press itself: the close
    // starts as fast as Escape.
    const bounds = dialog.getBoundingClientRect();
    if (event.clientX >= bounds.left && event.clientX <= bounds.right
      && event.clientY >= bounds.top && event.clientY <= bounds.bottom) return;
    event.preventDefault();
    onOpenChange(false);
  }

  function handleKeyDown(event: React.KeyboardEvent<HTMLDialogElement>) {
    const dialog = ref.current;
    if (!dialog) return;
    if (event.key === "Escape") {
      event.preventDefault();
      onOpenChange(false);
      return;
    }
    if (event.key !== "Tab") return;
    const items = focusOrder(dialog);
    if (!items.length) {
      event.preventDefault();
      dialog.focus();
      return;
    }
    const last = items[items.length - 1];
    const currentIndex = items.indexOf(document.activeElement as HTMLElement);
    if (currentIndex < 0) {
      // Arrow navigation may focus an unselected manual tab (tabIndex=-1).
      // Resume sequential navigation from its DOM position, not from the trap edge.
      const active = document.activeElement;
      const direction = event.shiftKey ? Node.DOCUMENT_POSITION_PRECEDING : Node.DOCUMENT_POSITION_FOLLOWING;
      const candidates = event.shiftKey ? [...items].reverse() : items;
      const next = active && dialog.contains(active)
        ? candidates.find(item => active.compareDocumentPosition(item) & direction) : undefined;
      event.preventDefault();
      (next ?? (event.shiftKey ? last : items[0])).focus();
      return;
    }
    if (event.shiftKey) {
      event.preventDefault();
      items[currentIndex <= 0 ? items.length - 1 : currentIndex - 1].focus();
    } else {
      event.preventDefault();
      items[currentIndex < 0 || currentIndex === items.length - 1 ? 0 : currentIndex + 1].focus();
    }
  }

  const header = (
    <div className="vx-dialog__header">
      {titleIcon ? <span className="vx-dialog__title-icon" aria-hidden="true">{titleIcon}</span> : null}
      <div>
        <h2 id={titleId} tabIndex={-1}>{title}</h2>
        {paragraphs.map((paragraph, index) => <p key={index} id={paragraphIds[index]}>{paragraph}</p>)}
      </div>
      {headerActions ? <div className="vx-dialog__header-actions">{headerActions}</div> : null}
      <IconButton label={closeLabel ?? t("common:a11y.closeDialog")} icon={<X size={18} />} data-dialog-close="true" onClick={() => onOpenChange(false)} />
    </div>
  );
  const body = children == null ? null : glide
    // The body glides to its content's height, so an error, a step or a new list
    // grows the dialog instead of snapping its edges.
    ? <SizeGlide className="vx-dialog__body" contentClassName="vx-dialog__flow">{children}</SizeGlide>
    : <div className="vx-dialog__body">{children}</div>;
  const errorSlot = <Collapse open={Boolean(error)}>{error ? <Notice tone="danger" className="vx-dialog__error">{error}</Notice> : null}</Collapse>;
  const footerSlot = footer ? <div className="vx-dialog__footer">{footer}</div> : null;

  return (
    <SelectionProjectionContext.Provider value={false}>
    <dialog
      ref={ref}
      className={cn("vx-dialog vx-overlay-motion", surfaceClassName ? "vx-dialog--sheet" : "vx-overlay-surface", className)}
      style={{
        "--vx-sheet-min-tint": Math.min(sheet.tint.dark[0], sheet.tint.light[0]),
        "--vx-sheet-blur": sheet.blur,
      } as React.CSSProperties}
      aria-labelledby={titleId}
      aria-describedby={paragraphIds.length ? paragraphIds.join(" ") : undefined}
      tabIndex={-1}
      onCancel={(event) => {
        event.preventDefault();
        onOpenChange(false);
      }}
      onClose={() => {
        // Native close events are queued: StrictMode or a rapid reopen may
        // already have returned this same dialog to the top layer.
        if (ref.current?.open) return;
        if (ref.current) {
          setDialogPresence(ref.current, false);
          notifyDialogLayer(ref.current, false);
        }
        // The native close already restored focus, or another surface (the
        // first-run tour reopening from this dialog) has claimed it. Only
        // restore when the browser left focus on the body or inside us.
        const active = document.activeElement;
        if ((!active || active === document.body || ref.current?.contains(active))
          && previousFocus.current?.isConnected) {
          previousFocus.current.focus();
        }
      }}
      onKeyDown={handleKeyDown}
      onPointerDown={handleBackdropPointerDown}
    >
      {surfaceClassName ? (
        <div className={cn("vx-dialog__surface vx-overlay-surface", surfaceClassName)}>
          {header}
          {body}
          {errorSlot}
          {footerSlot}
        </div>
      ) : <>{header}{body}{errorSlot}{footerSlot}</>}
      {dialogLayers}
    </dialog>
    </SelectionProjectionContext.Provider>
  );
}
