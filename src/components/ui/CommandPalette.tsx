import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Dialog } from "./Dialog";
import "./fluted-surface.css";
import "./command-palette.css";

export interface CommandPaletteItem {
  id: string;
  label: string;
  group: string;
  keywords?: string;
  shortcut?: readonly string[];
  onRun: () => void;
}

function isSubsequence(needle: string, haystack: string): boolean {
  let cursor = 0;
  for (let i = 0; i < needle.length; i++) {
    const found = haystack.indexOf(needle[i], cursor);
    if (found < 0) return false;
    cursor = found + 1;
  }
  return true;
}

function scoreField(needle: string, field: string): number {
  if (!field) return 0;
  const lower = field.toLocaleLowerCase();
  if (lower.startsWith(needle)) return 4;
  if (lower.includes(needle)) return 3;
  if (isSubsequence(needle, lower)) return 1;
  return 0;
}

/** Deterministic query scorer ranking label matches ahead of group or keyword matches. */
export function filterPaletteItems(
  items: readonly CommandPaletteItem[],
  rawQuery: string,
): CommandPaletteItem[] {
  const query = rawQuery.trim().toLocaleLowerCase();
  if (!query) return [...items];

  const scored: { item: CommandPaletteItem; score: number; index: number }[] = [];
  items.forEach((item, index) => {
    const score =
      scoreField(query, item.label) * 4
      + scoreField(query, item.group) * 2
      + scoreField(query, item.keywords ?? "");
    if (score > 0) scored.push({ item, score, index });
  });
  scored.sort((a, b) => b.score - a.score || a.index - b.index);
  return scored.map((entry) => entry.item);
}

/**
 * Context-free keyboard command palette using accessible combobox/listbox semantics
 * and voxel keycap hints.
 */
export function CommandPalette({
  open,
  onOpenChange,
  title,
  description,
  placeholder,
  emptyLabel,
  closeLabel,
  items,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  placeholder: string;
  emptyLabel: string;
  closeLabel: string;
  items: readonly CommandPaletteItem[];
}) {
  const listId = useId();
  const inputRef = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  // Pointer hover only moves the highlight. A scroll request is raised for
  // keyboard moves, search resets and opening, so an option partly visible at
  // the list edge is never pulled out from under the pointer.
  const [scrollRequest, setScrollRequest] = useState(0);
  const activeOptionRef = useRef<string | undefined>(undefined);

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setActiveIndex(0);
    setScrollRequest((current) => current + 1);
    inputRef.current?.focus();
  }, [open]);

  const filtered = useMemo(() => filterPaletteItems(items, query), [items, query]);
  const clampedIndex = filtered.length > 0 ? Math.min(activeIndex, filtered.length - 1) : -1;
  const activeItem = clampedIndex >= 0 ? filtered[clampedIndex] : undefined;
  const activeOptionId = activeItem ? `${listId}-${activeItem.id}` : undefined;
  activeOptionRef.current = activeOptionId;

  useEffect(() => {
    if (!open || scrollRequest === 0) return;
    const id = activeOptionRef.current;
    if (id) document.getElementById(id)?.scrollIntoView?.({ block: "nearest" });
  }, [open, scrollRequest]);

  function requestScroll() {
    setScrollRequest((current) => current + 1);
  }

  function runItem(item: CommandPaletteItem) {
    onOpenChange(false);
    item.onRun();
  }

  function handleKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (filtered.length === 0) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((current) => (current + 1) % filtered.length);
      requestScroll();
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((current) => (current - 1 + filtered.length) % filtered.length);
      requestScroll();
    } else if (event.key === "Home") {
      event.preventDefault();
      setActiveIndex(0);
      requestScroll();
    } else if (event.key === "End") {
      event.preventDefault();
      setActiveIndex(filtered.length - 1);
      requestScroll();
    } else if (event.key === "Enter" && activeItem) {
      event.preventDefault();
      runItem(activeItem);
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={title}
      description={description}
      closeLabel={closeLabel}
      className="vx-command-palette"
    >
      <div className="vx-command-palette__body">
        <div className="vx-fluted-accent" aria-hidden="true" />
        <input
          ref={inputRef}
          type="search"
          className="vx-command-palette__input"
          role="combobox"
          aria-expanded={Boolean(activeItem)}
          aria-controls={activeItem ? listId : undefined}
          aria-activedescendant={activeOptionId}
          aria-label={title}
          placeholder={placeholder}
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setActiveIndex(0);
            requestScroll();
          }}
          onKeyDown={handleKeyDown}
        />
        {filtered.length > 0 ? (
          <ul id={listId} className="vx-command-palette__list" role="listbox" aria-label={title}>
            {filtered.map((item, index) => {
              const selected = index === clampedIndex;
              return (
                <li
                  key={item.id}
                  id={`${listId}-${item.id}`}
                  role="option"
                  aria-selected={selected}
                  className="vx-command-palette__item"
                  onMouseEnter={() => setActiveIndex(index)}
                  onClick={() => runItem(item)}
                >
                  <div className="vx-command-palette__copy">
                    <span className="vx-command-palette__label">{item.label}</span>
                    <span className="vx-command-palette__meta">{item.group}</span>
                  </div>
                  {item.shortcut && item.shortcut.length > 0 ? (
                    <span className="vx-command-palette__keys" aria-hidden="true">
                      {item.shortcut.map((key, keyIndex) => (
                        <kbd className="vx-command-palette__keycap" key={`${key}-${keyIndex}`}>
                          {key}
                        </kbd>
                      ))}
                    </span>
                  ) : null}
                </li>
              );
            })}
          </ul>
        ) : (
          <p className="vx-command-palette__empty" role="status">
            {emptyLabel}
          </p>
        )}
      </div>
    </Dialog>
  );
}
