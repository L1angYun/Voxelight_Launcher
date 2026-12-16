import { Fragment, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { Search, SearchX, Sparkles, X } from "lucide-react";
import { useLumen } from "../../app/controller/LumenProvider";
import { ICON } from "../../design/icons";
import { IconButton } from "./Button";
import { composing } from "../../lib/composition";
import { Dialog } from "./Dialog";
import { Kbd } from "./Kbd";
import { SelectionGroup, SelectionMark } from "./SelectionMark";
import "./search-field.css";
import "./selection.css";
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

interface PaletteGroup {
  name: string;
  items: CommandPaletteItem[];
}

/**
 * The unfiltered palette keeps its authored group order so the headings read as
 * the map of the launcher. Filtering becomes one ranked list, with the group as
 * a quiet trailing label, so a query never has to be matched against four
 * separate islands.
 */
export function paletteGroups(
  items: readonly CommandPaletteItem[],
  filtered: readonly CommandPaletteItem[],
): PaletteGroup[] {
  const order: string[] = [];
  for (const item of items) if (!order.includes(item.group)) order.push(item.group);
  return order
    .map((name) => ({ name, items: filtered.filter((item) => item.group === name) }))
    .filter((group) => group.items.length > 0);
}

/**
 * Command palette with a stable top anchor, grouped browse mode, a ranked
 * filter mode and a direct hand-off to Lumen when it is configured.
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
  onAskLumen,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  placeholder: string;
  emptyLabel: string;
  closeLabel: string;
  items: readonly CommandPaletteItem[];
  /** A host-provided Lumen hand-off; otherwise the palette uses the app context. */
  onAskLumen?: (query: string) => void;
}) {
  const { t } = useTranslation();
  const lumen = useLumen();
  const listId = useId();
  const inputRef = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  // Pointer hover only moves the highlight. A scroll request is raised for
  // keyboard moves, search resets and opening, so an option partly visible at
  // the list edge is never pulled out from under the pointer.
  const [scrollRequest, setScrollRequest] = useState(0);
  const activeOptionRef = useRef<string | undefined>(undefined);
  /** The arrow key held down now; its picture in the footer goes down with it. */
  const [heldArrow, setHeldArrow] = useState<"ArrowUp" | "ArrowDown" | null>(null);

  const askLumen = onAskLumen ?? (lumen.configured
    ? (prompt: string) => lumen.openLumen({ prompt, autoSend: true })
    : undefined);

  useEffect(() => {
    if (!open) {
      setQuery("");
      setActiveIndex(0);
      setHeldArrow(null);
      return;
    }
    setQuery("");
    setActiveIndex(0);
    setScrollRequest((current) => current + 1);
    inputRef.current?.focus();
  }, [open]);

  const trimmedQuery = query.trim();
  const filtered = useMemo(() => filterPaletteItems(items, query), [items, query]);
  const browse = trimmedQuery.length === 0;
  const groups = useMemo(() => (browse ? paletteGroups(items, filtered) : []), [browse, filtered, items]);
  const flatItems = browse ? groups.flatMap((group) => group.items) : filtered;
  const askLumenRow = !browse && Boolean(askLumen);
  const askLumenId = `${listId}-ask`;
  const rowId = (item: CommandPaletteItem) => `${listId}-${item.id}`;
  const optionIds = askLumenRow
    ? [askLumenId, ...flatItems.map(rowId)]
    : flatItems.map(rowId);
  const clampedIndex = optionIds.length > 0 ? Math.min(activeIndex, optionIds.length - 1) : -1;
  const activeOptionId = clampedIndex >= 0 ? optionIds[clampedIndex] : undefined;
  const activeIsAsk = askLumenRow && clampedIndex === 0;
  const activeItem = clampedIndex < 0
    ? undefined
    : flatItems[clampedIndex - (askLumenRow ? 1 : 0)];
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

  function runAskLumen() {
    if (!askLumen || !trimmedQuery) return;
    onOpenChange(false);
    askLumen(trimmedQuery);
  }

  function handleKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (optionIds.length === 0 || composing(event.nativeEvent)) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setHeldArrow("ArrowDown");
      setActiveIndex((current) => (current + 1) % optionIds.length);
      requestScroll();
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setHeldArrow("ArrowUp");
      setActiveIndex((current) => (current - 1 + optionIds.length) % optionIds.length);
      requestScroll();
    } else if (event.key === "Home") {
      event.preventDefault();
      setActiveIndex(0);
      requestScroll();
    } else if (event.key === "End") {
      event.preventDefault();
      setActiveIndex(optionIds.length - 1);
      requestScroll();
    } else if (event.key === "Enter") {
      if (activeIsAsk) {
        event.preventDefault();
        runAskLumen();
      } else if (activeItem) {
        event.preventDefault();
        runItem(activeItem);
      }
    }
  }

  function optionElement(item: CommandPaletteItem, showGroup: boolean) {
    const selected = rowId(item) === activeOptionId;
    return (
      <li
        key={item.id}
        id={rowId(item)}
        role="option"
        aria-selected={selected}
        className="vx-command-palette__item"
        onMouseEnter={() => {
          const next = optionIds.indexOf(rowId(item));
          if (next >= 0) setActiveIndex(next);
        }}
        onClick={() => runItem(item)}
      >
        {selected ? <SelectionMark location={rowId(item)} /> : null}
        <span className="vx-command-palette__label">{item.label}</span>
        {showGroup ? <span className="vx-command-palette__meta">{item.group}</span> : null}
        {item.shortcut && item.shortcut.length > 0 ? (
          <span className="vx-command-palette__keys" aria-hidden="true">
            {item.shortcut.map((key, keyIndex) => (
              <Fragment key={`${key}-${keyIndex}`}>
                {keyIndex > 0 ? <span className="vx-command-palette__plus">+</span> : null}
                <Kbd>{key}</Kbd>
              </Fragment>
            ))}
          </span>
        ) : null}
      </li>
    );
  }

  const enterKey = t("shell:shortcuts.keys.enter");
  const escapeKey = t("shell:shortcuts.keys.esc");

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      glide={false}
      title={title}
      description={description}
      closeLabel={closeLabel}
      className="vx-command-palette"
    >
      <div className="vx-command-palette__body">
        <div className="vx-search-field vx-search-field--md vx-command-palette__search">
          <span className="vx-search-field__icon" aria-hidden="true">
            <Search size={ICON.md} />
          </span>
          <input
            ref={inputRef}
            type="search"
            className="vx-search-field__input vx-command-palette__input"
            role="combobox"
            aria-autocomplete="list"
            aria-expanded={optionIds.length > 0}
            aria-controls={optionIds.length > 0 ? listId : undefined}
            aria-activedescendant={activeOptionId}
            aria-label={title}
            placeholder={placeholder}
            value={query}
            autoComplete="off"
            spellCheck={false}
            onChange={(event) => {
              setQuery(event.target.value);
              setActiveIndex(0);
              requestScroll();
            }}
            onKeyDown={handleKeyDown}
            onKeyUp={() => setHeldArrow(null)}
            onBlur={() => setHeldArrow(null)}
          />
          {query.length > 0 ? (
            <IconButton
              size="sm"
              variant="ghost"
              className="vx-search-field__clear"
              icon={<X size={ICON.sm} />}
              label={t("common:actions.clear")}
              onClick={() => {
                setQuery("");
                setActiveIndex(0);
                requestScroll();
                inputRef.current?.focus();
              }}
            />
          ) : null}
        </div>
        {optionIds.length > 0 ? (
          <SelectionGroup>
          <ul
            key={browse ? "browse" : "ranked"}
            id={listId}
            className="vx-command-palette__list"
            role="listbox"
            aria-label={title}
          >
            {browse ? groups.map((group, groupIndex) => {
              const headingId = `${listId}-group-${groupIndex}`;
              return (
                <li role="group" aria-labelledby={headingId} key={group.name}>
                  <span id={headingId} className="vx-command-palette__group">{group.name}</span>
                  <ul role="none" className="vx-command-palette__group-items">
                    {group.items.map((item) => optionElement(item, false))}
                  </ul>
                </li>
              );
            }) : (
              <>
                {askLumenRow ? (
                  <li
                    id={askLumenId}
                    role="option"
                    aria-selected={activeIsAsk}
                    className="vx-command-palette__item vx-command-palette__item--ask"
                    onMouseEnter={() => setActiveIndex(0)}
                    onClick={runAskLumen}
                  >
                    {activeIsAsk ? <SelectionMark location={askLumenId} /> : null}
                    <Sparkles className="vx-command-palette__ask-icon" size={ICON.md} aria-hidden="true" />
                    <span className="vx-command-palette__label">
                      {t("shell:palette.askLumen", { query: trimmedQuery })}
                    </span>
                  </li>
                ) : null}
                {flatItems.map((item) => optionElement(item, true))}
              </>
            )}
          </ul>
          </SelectionGroup>
        ) : (
          <div className="vx-command-palette__empty" role="status">
            <SearchX size={ICON.xl} aria-hidden="true" />
            <p>{browse ? emptyLabel : t("shell:palette.noResults", { query: trimmedQuery })}</p>
          </div>
        )}
        <div className="vx-command-palette__footer">
          <span className="vx-command-palette__hint">
            <Kbd data-pressed={heldArrow === "ArrowUp" || undefined}>↑</Kbd>
            <Kbd data-pressed={heldArrow === "ArrowDown" || undefined}>↓</Kbd>
            <span>{t("shell:palette.hints.select")}</span>
          </span>
          <span className="vx-command-palette__hint">
            <Kbd>{enterKey}</Kbd>
            <span>{t("shell:palette.hints.run")}</span>
          </span>
          <span className="vx-command-palette__hint">
            <Kbd>{escapeKey}</Kbd>
            <span>{t("shell:palette.hints.close")}</span>
          </span>
          {askLumen ? (
            <span className="vx-command-palette__hint">
              <Kbd>{t("shell:shortcuts.keys.ctrl")}</Kbd>
              <span className="vx-command-palette__plus">+</span>
              <Kbd>{t("shell:shortcuts.keys.shift")}</Kbd>
              <span className="vx-command-palette__plus">+</span>
              <Kbd>K</Kbd>
              <span>{t("shell:shortcuts.actions.assistant")}</span>
            </span>
          ) : null}
        </div>
      </div>
    </Dialog>
  );
}
