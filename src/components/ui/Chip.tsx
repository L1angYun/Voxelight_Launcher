import { X } from "lucide-react";
import type { HTMLAttributes, KeyboardEvent, ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ICON } from "../../design/icons";
import { cn } from "../../lib/utils";
import "./badge.css";

export interface ChipProps extends Omit<HTMLAttributes<HTMLSpanElement>, "children"> {
  label: ReactNode;
  onRemove?: () => void;
  removeLabel?: string;
  disabled?: boolean;
  className?: string;
}

export function Chip({
  label,
  onRemove,
  removeLabel,
  disabled = false,
  className,
  onKeyDown,
  ...rest
}: ChipProps) {
  const { t } = useTranslation();

  function handleKeyDown(event: KeyboardEvent<HTMLSpanElement>) {
    onKeyDown?.(event);
    if (event.defaultPrevented || disabled || !onRemove) return;
    if (event.key === "Backspace" || event.key === "Delete") {
      event.preventDefault();
      onRemove();
    }
  }

  return (
    <span
      {...rest}
      className={cn("vx-chip", onRemove && "vx-chip--removable", className)}
      data-disabled={disabled ? "true" : undefined}
      onKeyDown={handleKeyDown}
    >
      <span className="vx-chip__label">{label}</span>
      {onRemove ? (
        <button
          type="button"
          className="vx-chip__remove"
          aria-label={removeLabel ?? t("common:actions.remove")}
          disabled={disabled}
          onClick={onRemove}
        >
          <X size={ICON.xs} aria-hidden="true" />
        </button>
      ) : null}
    </span>
  );
}
