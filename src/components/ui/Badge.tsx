import type { HTMLAttributes, ReactNode } from "react";
import { cn } from "../../lib/utils";
import "./badge.css";

export type BadgeTone = "neutral" | "info" | "success" | "warning" | "danger";
export type BadgeVariant = "soft" | "outline";

export interface BadgeProps extends Omit<HTMLAttributes<HTMLSpanElement>, "children"> {
  tone?: BadgeTone;
  variant?: BadgeVariant;
  children: ReactNode;
  className?: string;
}

export function Badge({
  tone = "neutral",
  variant = "soft",
  children,
  className,
  ...rest
}: BadgeProps) {
  return (
    <span
      {...rest}
      className={cn("vx-badge", `vx-badge--${tone}`, `vx-badge--${variant}`, className)}
      data-tone={tone}
      data-variant={variant}
    >
      {children}
    </span>
  );
}
