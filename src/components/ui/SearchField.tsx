import {
  forwardRef,
  useCallback,
  useEffect,
  useRef,
  type InputHTMLAttributes,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { Search, X } from "lucide-react";
import { ICON } from "../../design/icons";
import { composing } from "../../lib/composition";
import { cn } from "../../lib/utils";
import { IconButton } from "./Button";
import "./search-field.css";

interface SearchTargetEntry {
  input: HTMLInputElement;
  priority: number;
  order: number;
}

let nextTargetOrder = 0;
const searchTargetRegistry = new Map<HTMLInputElement, SearchTargetEntry>();

function isTargetVisible(input: HTMLInputElement): boolean {
  if (!input.isConnected) return false;
  if (input.closest("[inert], [hidden], [aria-hidden='true']")) return false;
  if (typeof input.checkVisibility === "function" && !input.checkVisibility({ visibilityProperty: true })) {
    return false;
  }
  let current: HTMLElement | null = input;
  while (current) {
    if (current.hasAttribute("hidden")) return false;
    if (typeof getComputedStyle === "function") {
      const style = getComputedStyle(current);
      if (style.display === "none" || style.visibility === "hidden") return false;
    }
    current = current.parentElement;
  }
  return true;
}

/** Registers a search input for global Ctrl+F focus routing; returns an unregister callback. */
export function registerSearchTarget(input: HTMLInputElement, priority = 0): () => void {
  const entry: SearchTargetEntry = { input, priority, order: ++nextTargetOrder };
  searchTargetRegistry.set(input, entry);
  return () => {
    const current = searchTargetRegistry.get(input);
    if (current === entry) {
      searchTargetRegistry.delete(input);
    }
  };
}

/** Focuses the highest-priority visible enabled registered search input. */
export function focusRegisteredSearchTarget(): boolean {
  const candidates = [...searchTargetRegistry.values()]
    .filter((entry) => !entry.input.disabled && isTargetVisible(entry.input))
    .sort((a, b) => (b.priority !== a.priority ? b.priority - a.priority : b.order - a.order));
  const target = candidates[0];
  if (!target) return false;
  target.input.focus();
  return true;
}

export interface SearchFieldProps
  extends Omit<InputHTMLAttributes<HTMLInputElement>, "size" | "value" | "onChange" | "onSubmit" | "type"> {
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  label: string;
  size?: "md" | "lg";
  clearLabel?: string;
  trailing?: ReactNode;
  disabled?: boolean;
  id?: string;
  name?: string;
  shortcutPriority?: number;
  registerCtrlF?: boolean;
  className?: string;
  onSubmit?: (value: string) => void;
}

/** Shared search input with leading search glyph, inline clear action, and Ctrl+F registration. */
export const SearchField = forwardRef<HTMLInputElement, SearchFieldProps>(function SearchField(
  {
    value,
    onChange,
    placeholder,
    label,
    size = "md",
    clearLabel,
    trailing,
    disabled = false,
    id,
    name,
    shortcutPriority = 0,
    registerCtrlF = true,
    className,
    onKeyDown,
    onSubmit,
    ...rest
  },
  forwardedRef,
) {
  const { t } = useTranslation();
  const inputRef = useRef<HTMLInputElement | null>(null);

  const assignRef = useCallback(
    (node: HTMLInputElement | null) => {
      inputRef.current = node;
      if (typeof forwardedRef === "function") {
        forwardedRef(node);
      } else if (forwardedRef) {
        forwardedRef.current = node;
      }
    },
    [forwardedRef],
  );

  useEffect(() => {
    const input = inputRef.current;
    if (!registerCtrlF || !input) return;
    return registerSearchTarget(input, shortcutPriority);
  }, [registerCtrlF, shortcutPriority]);

  function handleKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    onKeyDown?.(event);
    if (!event.defaultPrevented && event.key === "Enter" && onSubmit && !composing(event.nativeEvent)) {
      event.preventDefault();
      onSubmit(value);
    }
  }

  return (
    <div
      className={cn("vx-search-field", `vx-search-field--${size}`, className)}
      data-size={size}
      data-disabled={disabled || undefined}
    >
      <span className="vx-search-field__icon" aria-hidden="true">
        <Search size={ICON.md} />
      </span>
      <input
        {...rest}
        ref={assignRef}
        id={id}
        name={name}
        type="search"
        className="vx-search-field__input"
        aria-label={label}
        value={value}
        placeholder={placeholder}
        disabled={disabled}
        onChange={(event) => onChange(event.target.value)}
        onKeyDown={handleKeyDown}
      />
      {value.length > 0 && !disabled ? (
        <IconButton
          size="sm"
          variant="ghost"
          className="vx-search-field__clear"
          icon={<X size={ICON.sm} />}
          label={clearLabel ?? t("common:actions.clear")}
          onClick={() => {
            onChange("");
            inputRef.current?.focus();
          }}
        />
      ) : null}
      {trailing ? <span className="vx-search-field__trailing">{trailing}</span> : null}
    </div>
  );
});
