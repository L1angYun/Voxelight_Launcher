import { CircleAlert, CircleCheck, Info, TriangleAlert, X } from "lucide-react";
import type { HTMLAttributes, ReactNode } from "react";
import { ICON } from "../../design/icons";
import { cn } from "../../lib/utils";
import { IconButton } from "./Button";
import "./notice.css";

export type NoticeTone = "info" | "success" | "warning" | "danger";
export type NoticeLive = "auto" | "alert" | "status" | "off";

const NOTICE_ICONS = {
  info: Info,
  success: CircleCheck,
  warning: TriangleAlert,
  danger: CircleAlert,
} as const;

export interface NoticeProps extends Omit<HTMLAttributes<HTMLDivElement>, "title" | "children"> {
  tone?: NoticeTone;
  title?: ReactNode;
  children?: ReactNode;
  actions?: ReactNode;
  live?: NoticeLive;
  className?: string;
  /** Ends the notice; with a name, the notice offers a close control as a notification does. */
  onDismiss?: () => void;
  dismissLabel?: string;
}

function resolveNoticeRole(tone: NoticeTone, live: NoticeLive): "alert" | "status" | undefined {
  if (live === "off") return undefined;
  if (live === "alert") return "alert";
  if (live === "status") return "status";
  return tone === "danger" ? "alert" : "status";
}

export function Notice({
  tone = "info",
  title,
  children,
  actions,
  live = "auto",
  className,
  onDismiss,
  dismissLabel,
  ...rest
}: NoticeProps) {
  const Icon = NOTICE_ICONS[tone];
  const role = resolveNoticeRole(tone, live);

  return (
    <div
      {...rest}
      className={cn("vx-notice", `vx-notice--${tone}`, className)}
      data-tone={tone}
      role={role}
    >
      <span className="vx-notice__icon" aria-hidden="true">
        <Icon size={ICON.md} />
      </span>
      <div className="vx-notice__content">
        {title ? <p className="vx-notice__title">{title}</p> : null}
        {children ? <div className="vx-notice__body">{children}</div> : null}
      </div>
      {actions ? <div className="vx-notice__actions">{actions}</div> : null}
      {onDismiss && dismissLabel ? (
        <IconButton className="vx-notice__dismiss" size="sm" label={dismissLabel} icon={<X size={ICON.sm} />} onClick={onDismiss} />
      ) : null}
    </div>
  );
}
