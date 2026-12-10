import {
  createContext,
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type FocusEvent,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { Check } from "lucide-react";
import { ICON } from "../../design/icons";
import { cn } from "../../lib/utils";
import { LatticeFrame } from "../../visual/lattice/LatticeFrame";
import "./choice-card.css";

export type ChoiceOrientation = "horizontal" | "vertical" | "grid";

export interface ChoiceGroupProps<Value extends string = string> {
  value: Value;
  onChange: (value: Value) => void;
  label?: string;
  labelledBy?: string;
  orientation?: ChoiceOrientation;
  className?: string;
  children: ReactNode;
}

export interface ChoiceCardProps {
  value: string;
  title: ReactNode;
  description?: ReactNode;
  icon?: ReactNode;
  badge?: ReactNode;
  disabled?: boolean;
  className?: string;
  children?: ReactNode;
  /** A compact option inside a form: no lattice frame or cursor-halo card,
      a native focus ring, and a round indicator instead of the check. */
  plain?: boolean;
}

interface ChoiceGroupContextValue {
  value: string;
  tabStopValue: string | null;
  onSelect: (value: string) => void;
  onArrowNavigate: (event: KeyboardEvent<HTMLButtonElement>, currentValue: string) => boolean;
  syncTabStop: () => void;
}

const ChoiceGroupContext = createContext<ChoiceGroupContextValue | null>(null);

function isFocusVisible(element: HTMLElement): boolean {
  try {
    return element.matches(":focus-visible");
  } catch {
    return true;
  }
}

/** Accessible radiogroup container managing roving tabIndex and arrow-key selection for ChoiceCard. */
export function ChoiceGroup<Value extends string = string>({
  value,
  onChange,
  label,
  labelledBy,
  orientation = "horizontal",
  className,
  children,
}: ChoiceGroupProps<Value>) {
  const groupRef = useRef<HTMLDivElement>(null);
  const [tabStopValue, setTabStopValue] = useState<string | null>(null);

  const syncTabStop = useCallback(() => {
    const group = groupRef.current;
    if (!group) return;
    const radios = [...group.querySelectorAll<HTMLButtonElement>('[role="radio"]')].filter(
      (element) => element.closest('[role="radiogroup"]') === group,
    );
    const selectedEnabled = radios.find(
      (element) => element.dataset.choiceValue === value && !element.disabled,
    );
    const nextTabStop =
      selectedEnabled?.dataset.choiceValue ??
      radios.find((element) => !element.disabled)?.dataset.choiceValue ??
      null;
    setTabStopValue((previous) => (previous === nextTabStop ? previous : nextTabStop));
  }, [value]);

  useLayoutEffect(() => {
    syncTabStop();
  }, [syncTabStop, children]);

  const onSelect = useCallback(
    (nextValue: string) => {
      onChange(nextValue as Value);
    },
    [onChange],
  );

  const onArrowNavigate = useCallback(
    (event: KeyboardEvent<HTMLButtonElement>, currentValue: string) => {
      const group = groupRef.current;
      if (!group) return false;

      let step: number | "home" | "end" | undefined;
      if (event.key === "ArrowRight" || event.key === "ArrowDown") step = 1;
      else if (event.key === "ArrowLeft" || event.key === "ArrowUp") step = -1;
      else if (event.key === "Home") step = "home";
      else if (event.key === "End") step = "end";
      if (step === undefined) return false;

      const enabled = [...group.querySelectorAll<HTMLButtonElement>('[role="radio"]:not(:disabled)')].filter(
        (element) => element.closest('[role="radiogroup"]') === group,
      );
      if (enabled.length === 0) return false;

      let currentIndex = enabled.indexOf(event.currentTarget);
      if (currentIndex === -1) {
        currentIndex = enabled.findIndex((element) => element.dataset.choiceValue === currentValue);
      }
      if (currentIndex === -1) currentIndex = 0;

      let nextIndex: number;
      if (step === "home") nextIndex = 0;
      else if (step === "end") nextIndex = enabled.length - 1;
      else nextIndex = (currentIndex + step + enabled.length) % enabled.length;

      const target = enabled[nextIndex];
      const nextValue = target.dataset.choiceValue;
      target.focus();
      if (nextValue !== undefined && nextValue !== value) {
        onChange(nextValue as Value);
      }
      return true;
    },
    [onChange, value],
  );

  const contextValue = useMemo<ChoiceGroupContextValue>(
    () => ({
      value,
      tabStopValue,
      onSelect,
      onArrowNavigate,
      syncTabStop,
    }),
    [onArrowNavigate, onSelect, syncTabStop, tabStopValue, value],
  );

  return (
    <ChoiceGroupContext.Provider value={contextValue}>
      <div
        ref={groupRef}
        role="radiogroup"
        aria-label={label}
        aria-labelledby={labelledBy}
        aria-orientation={orientation === "grid" ? undefined : orientation}
        className={cn("vx-choice-group", className)}
        data-orientation={orientation}
      >
        {children}
      </div>
    </ChoiceGroupContext.Provider>
  );
}

/** Lattice-framed radio choice card with neutral selection fill and top-right check mark. */
export function ChoiceCard({
  value,
  title,
  description,
  icon,
  badge,
  disabled = false,
  className,
  children,
  plain = false,
}: ChoiceCardProps) {
  const group = useContext(ChoiceGroupContext);
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);

  const selected = group ? group.value === value : false;
  const tabIndex = disabled
    ? -1
    : group
      ? group.tabStopValue !== null
        ? group.tabStopValue === value
          ? 0
          : -1
        : selected
          ? 0
          : -1
      : 0;

  useLayoutEffect(() => {
    group?.syncTabStop();
  }, [disabled, group, value]);

  function handleFocus(event: FocusEvent<HTMLButtonElement>) {
    setFocused(isFocusVisible(event.currentTarget));
  }

  function handleKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (event.key === " " || event.key === "Enter") {
      event.preventDefault();
      if (!disabled) {
        group?.onSelect(value);
      }
      return;
    }
    if (group?.onArrowNavigate(event, value)) {
      event.preventDefault();
    }
  }

  return (
    <button
      type="button"
      role="radio"
      aria-checked={selected}
      disabled={disabled}
      tabIndex={tabIndex}
      data-choice-value={value}
      data-selected={selected || undefined}
      data-visual-owner={plain ? undefined : "lattice"}
      data-plain={plain || undefined}
      className={cn("vx-choice-card", className)}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      onFocus={handleFocus}
      onBlur={() => setFocused(false)}
      onClick={() => {
        if (!disabled) {
          group?.onSelect(value);
        }
      }}
      onKeyDown={handleKeyDown}
    >
      {plain ? null : <LatticeFrame hovered={hovered} focused={focused} selected={selected} signature={value} />}
      {icon ? (
        <span className="vx-choice-card__icon" aria-hidden="true">
          {icon}
        </span>
      ) : null}
      <span className="vx-choice-card__body">
        <span className="vx-choice-card__header">
          <span className="vx-choice-card__title">{title}</span>
          {badge ? <span className="vx-choice-card__badge">{badge}</span> : null}
        </span>
        {description ? <span className="vx-choice-card__description">{description}</span> : null}
        {children ? <span className="vx-choice-card__extra">{children}</span> : null}
      </span>
      {plain ? <span className="vx-choice-card__dot" aria-hidden="true" /> : selected ? (
        <span className="vx-choice-card__check" aria-hidden="true">
          <Check size={ICON.md} />
        </span>
      ) : null}
    </button>
  );
}
