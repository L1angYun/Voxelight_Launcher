import { CircleAlert } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { copyText } from "../../lib/clipboard";
import { cn } from "../../lib/utils";
import { ICON } from "../../design/icons";
import { Button } from "./Button";
import { Notice } from "./Notice";
import "./error-surface.css";

/**
 * A failure that replaces a whole page or view: a calm panel with what went
 * wrong, a way out (retry), and the technical message folded away for support.
 */
export function ErrorPanel({
  title,
  description,
  details,
  detailsLabel,
  retryLabel,
  onRetry,
  copyLabel,
  copiedLabel,
  className,
  headingLevel = 1,
  ...rest
}: {
  title: string;
  description?: string;
  /** The raw message for support; shown folded, and copied by the copy action. */
  details?: string;
  detailsLabel?: string;
  retryLabel: string;
  onRetry: () => void;
  copyLabel?: string;
  copiedLabel?: string;
  className?: string;
  headingLevel?: 1 | 2;
  "data-page-error"?: string;
}) {
  const Heading = headingLevel === 1 ? "h1" : "h2";
  const [copied, setCopied] = useState(false);
  const copiedTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => { if (copiedTimer.current) clearTimeout(copiedTimer.current); }, []);
  const detailsRef = useRef<HTMLDetailsElement>(null);
  const canCopy = Boolean(details && copyLabel);
  async function copy() {
    if (!details) return;
    if (!await copyText(details)) {
      setCopied(false);
      // Without the clipboard the text itself is the way out: show it selected.
      const panel = detailsRef.current;
      const code = panel?.querySelector("code");
      if (!panel || !code) return;
      panel.open = true;
      window.getSelection()?.selectAllChildren(code);
      return;
    }
    setCopied(true);
    if (copiedTimer.current) clearTimeout(copiedTimer.current);
    copiedTimer.current = setTimeout(() => setCopied(false), 1600);
  }
  return (
    <section {...rest} className={cn("vx-error-panel", className)} role="alert">
      <div className="vx-error-panel__card">
        <span className="vx-error-panel__icon" aria-hidden="true"><CircleAlert size={ICON.lg} /></span>
        <Heading className="vx-error-panel__title">{title}</Heading>
        {description ? <p className="vx-error-panel__description">{description}</p> : null}
        {details ? (
          <details ref={detailsRef} className="vx-error-panel__details">
            <summary>{detailsLabel ?? "Details"}</summary>
            <code>{details}</code>
          </details>
        ) : null}
        <div className="vx-error-panel__actions">
          <Button variant="primary" onClick={onRetry}>{retryLabel}</Button>
          {canCopy ? (
            <Button variant="secondary" onClick={() => void copy()} aria-live="polite">
              {copied ? copiedLabel ?? copyLabel : copyLabel}
            </Button>
          ) : null}
        </div>
      </div>
    </section>
  );
}

/**
 * A failure inside a page that still works around it: a request that did not
 * load. It says what failed and offers the next step in place.
 */
export function ErrorBanner({
  message,
  hint,
  actions,
  className,
  ...rest
}: {
  message: ReactNode;
  hint?: ReactNode;
  /** Retry and any secondary action, as small buttons. */
  actions?: ReactNode;
  className?: string;
  "data-error-banner"?: string;
}) {
  return (
    <Notice
      tone="danger"
      live="alert"
      actions={actions}
      className={cn("vx-error-banner", className)}
      {...rest}
    >
      <div className="vx-error-banner__text">
        <p className="vx-error-banner__message">{message}</p>
        {hint ? <p className="vx-error-banner__hint">{hint}</p> : null}
      </div>
    </Notice>
  );
}
