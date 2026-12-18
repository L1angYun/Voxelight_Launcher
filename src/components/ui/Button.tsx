import { cloneElement, forwardRef, isValidElement, useImperativeHandle, useRef, Fragment, type ButtonHTMLAttributes, type ReactElement, type ReactNode } from "react";
import { cn } from "../../lib/utils";
import { ICON } from "../../design/icons";
import { useHeldFocus } from "../../lib/useHeldFocus";

const BUTTON_ICON_SIZE = { sm: ICON.sm, md: ICON.md, lg: ICON.lg } as const;

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: "primary" | "secondary" | "ghost";
  tone?: "default" | "danger";
  icon?: ReactNode;
  loading?: boolean;
  size?: "sm" | "md" | "lg";
}

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = "secondary", tone = "default", icon, loading = false, size = "md", className, children, disabled, type = "button", ...props },
  ref,
) {
  const button = useRef<HTMLButtonElement>(null);
  useImperativeHandle(ref, () => button.current!, []);
  const off = Boolean(disabled || loading);
  useHeldFocus(button, off);
  const iconSize = BUTTON_ICON_SIZE[size];
  const iconElement = isValidElement<Record<string, unknown>>(icon) && icon.type !== Fragment
    ? icon as ReactElement<Record<string, unknown>>
    : null;
  const sizedIcon = iconElement
    ? cloneElement(iconElement, {
        width: iconSize,
        height: iconSize,
        ...("strokeWidth" in iconElement.props ? { strokeWidth: undefined } : {}),
        ...("absoluteStrokeWidth" in iconElement.props ? { absoluteStrokeWidth: undefined } : {}),
      })
    : icon;
  return (
    <button
      {...props}
      ref={button}
      type={type}
      className={cn("vx-button", `vx-button--${variant}`, `vx-button--tone-${tone}`, `vx-button--${size}`, className)}
      data-variant={variant}
      data-tone={tone}
      disabled={off}
      aria-busy={loading || undefined}
    >
      {icon ? <span className="vx-button__icon" aria-hidden="true">{sizedIcon}</span> : null}
      {/* An icon-only button has no label: an empty one would still take the
          gap beside the icon and push the icon off the middle. */}
      {children == null || children === false || children === "" ? null : <span className="vx-button__label">{children}</span>}
    </button>
  );
});

export const IconButton = forwardRef<HTMLButtonElement, ButtonProps & { label: string; icon: ReactNode }>(
  function IconButton({ label, icon, title = label, ...props }, ref) {
    return (
      <Button {...props} className={cn("vx-button--icon", props.className)} ref={ref} variant={props.variant ?? "ghost"} icon={icon} aria-label={label} title={title}>
        <span className="sr-only">{label}</span>
      </Button>
    );
  },
);
