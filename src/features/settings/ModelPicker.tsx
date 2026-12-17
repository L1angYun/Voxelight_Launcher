import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import { Check, ChevronDown } from "lucide-react";
import { AnchoredPopup, useAnchoredPopup } from "../../components/ui/AnchoredListbox";
import { GlassSurface } from "../../visual/glass/GlassSystem";
import type { AssistantModelInfo } from "../../lib/assistantTypes";

export interface ModelPickerProps {
  id?: string;
  value: string;
  onChange: (value: string) => void;
  onCommit: (input: HTMLInputElement) => void;
  models: AssistantModelInfo[];
  label: string;
  /** Names the list button, which shows every model whatever is typed. */
  listLabel: string;
  placeholder?: string;
  describedBy?: string;
}

/**
 * A model name field with the provider's list under it: typing filters the
 * list, and any name can still be typed, for a provider without a list.
 */
export function ModelPicker({ id, value, onChange, onCommit, models, label, listLabel, placeholder, describedBy }: ModelPickerProps) {
  const listId = `${useId()}-models`;
  const anchorRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  // Null shows the whole list; typed text narrows it.
  const [query, setQuery] = useState<string | null>(null);
  const [activeIndex, setActiveIndex] = useState(-1);
  const shown = useMemo(() => {
    const needle = query?.trim().toLocaleLowerCase() ?? "";
    return needle ? models.filter((model) => `${model.id} ${model.name ?? ""}`.toLocaleLowerCase().includes(needle)) : models;
  }, [models, query]);
  const popup = useAnchoredPopup({
    triggerRef: anchorRef as unknown as RefObject<HTMLButtonElement | null>,
    count: Math.max(1, shown.length),
    row: shown.some((model) => model.name || model.ownedBy) ? "lg" : "md",
    minimumWidth: 240,
  });
  const { open, openRef, show, close, popupRef, scrollRef } = popup;
  const canOpen = models.length > 0;

  useLayoutEffect(() => {
    if (open && shown.length === 0) close();
  }, [close, open, shown.length]);
  useEffect(() => {
    if (!canOpen && openRef.current) close();
  }, [canOpen, close, openRef]);
  useLayoutEffect(() => {
    const list = scrollRef.current;
    const option = list?.children[activeIndex] as HTMLElement | undefined;
    if (!open || !list || !option) return;
    if (option.offsetTop < list.scrollTop) list.scrollTop = option.offsetTop;
    else if (option.offsetTop + option.offsetHeight > list.scrollTop + list.clientHeight) list.scrollTop = option.offsetTop + option.offsetHeight - list.clientHeight;
  }, [activeIndex, open, scrollRef]);

  function openList(nextQuery: string | null) {
    if (!canOpen) return;
    setQuery(nextQuery);
    const list = nextQuery?.trim() ? models.filter((model) => `${model.id} ${model.name ?? ""}`.toLocaleLowerCase().includes(nextQuery.trim().toLocaleLowerCase())) : models;
    if (list.length === 0) { close(); return; }
    setActiveIndex(Math.max(0, list.findIndex((model) => model.id === value)));
    show();
  }
  function choose(index: number) {
    const model = shown[index];
    if (!model) return;
    onChange(model.id);
    // Choosing an exact match confirms the field even if its text did not change.
    if (inputRef.current) onCommit(inputRef.current);
    setQuery(null);
    close();
    inputRef.current?.focus({ preventScroll: true });
  }
  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.nativeEvent.isComposing) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      if (!canOpen) return;
      event.preventDefault();
      if (!openRef.current) { openList(query); return; }
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActiveIndex((current) => Math.max(0, Math.min(shown.length - 1, current + step)));
      return;
    }
    if (event.key === "Enter" && openRef.current && activeIndex >= 0) {
      event.preventDefault();
      choose(activeIndex);
      return;
    }
    if (event.key === "Escape" && openRef.current) {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    if (event.key === "Tab" && openRef.current) close();
  }

  const active = open && activeIndex >= 0 && activeIndex < shown.length ? activeIndex : -1;
  return (
    <div className="vx-model-picker" ref={anchorRef} data-open={open || undefined}>
      <input
        ref={inputRef}
        id={id}
        role="combobox"
        aria-label={label}
        aria-autocomplete="list"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        aria-activedescendant={active >= 0 ? `${listId}-${active}` : undefined}
        aria-describedby={describedBy}
        autoComplete="off"
        spellCheck={false}
        value={value}
        placeholder={placeholder}
        onChange={(event) => {
          onChange(event.target.value);
          if (event.target.value.trim()) openList(event.target.value);
          else { setQuery(null); close(); }
        }}
        onKeyDown={onKeyDown}
        onBlur={(event) => {
          const next = event.relatedTarget as Node | null;
          if (openRef.current && !anchorRef.current?.contains(next) && !popupRef.current?.contains(next)) close();
        }}
      />
      {canOpen ? (
        <button
          type="button"
          className="vx-model-picker__toggle"
          tabIndex={-1}
          aria-label={listLabel}
          title={listLabel}
          aria-expanded={open}
          onPointerDown={(event) => event.preventDefault()}
          onClick={() => {
            if (openRef.current) close();
            else { openList(null); inputRef.current?.focus({ preventScroll: true }); }
          }}
        >
          <ChevronDown className="vx-disclosure-chevron" size={16} aria-hidden="true" />
        </button>
      ) : null}
      <AnchoredPopup popup={popup} className="vx-listbox-popover vx-model-picker__popover">
        <GlassSurface variant="menu" className="vx-listbox-surface vx-overlay-motion">
          <ul ref={(element) => { scrollRef.current = element; }} id={listId} role="listbox" aria-label={label}
            className="vx-select__listbox vx-anchored-popup__scroll">
            {shown.map((model, index) => {
              const meta = model.name && model.name !== model.id ? model.name : model.ownedBy;
              return (
                <li key={model.id} id={`${listId}-${index}`} role="option" aria-selected={model.id === value}
                  data-active={index === active} className="vx-select__option"
                  onPointerDown={(event) => event.preventDefault()}
                  onPointerMove={(event) => { if (event.pointerType === "mouse" || event.pointerType === "pen") setActiveIndex(index); }}
                  onClick={() => choose(index)}>
                  <span className="vx-select__text">
                    <span className="vx-select__value vx-model-picker__id" title={model.id}>{model.id}</span>
                    {meta ? <span className="vx-select__metadata" title={meta}>{meta}</span> : null}
                  </span>
                  {model.id === value ? <Check size={16} data-selected-mark aria-hidden="true" /> : null}
                </li>
              );
            })}
          </ul>
        </GlassSurface>
      </AnchoredPopup>
    </div>
  );
}
