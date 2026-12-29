import { useEffect, useRef, useState } from "react";
import { assistantBinding, navigationRegistry, type RegistryItem } from "./registry";
import type { NavigationPage } from "./FloatingNav";

const textEntrySelector = [
  "input:not([type=checkbox]):not([type=radio]):not([type=button]):not([type=submit]):not([type=reset]):not([type=range]):not([type=color]):not([type=file])",
  "textarea",
  "select",
  '[contenteditable]:not([contenteditable="false"])',
].join(", ");

function isTextEntry(target: EventTarget | null): boolean {
  const candidates = [target, document.activeElement];
  return candidates.some((candidate) => candidate instanceof Element && Boolean(candidate.closest(textEntrySelector)));
}

function isVisible(element: HTMLElement): boolean {
  if (element.hidden || element.closest("[hidden], [inert], [aria-hidden='true']")) return false;
  if (typeof window.getComputedStyle !== "function") return true;
  for (let node: Element | null = element; node; node = node.parentElement) {
    const style = window.getComputedStyle(node);
    if (style.display === "none" || style.visibility === "hidden") return false;
  }
  return true;
}

export interface UseShortcutsOptions {
  navigate: (page: NavigationPage) => void;
  implemented: ReadonlySet<NavigationPage>;
  onOpenAssistant?: () => void;
  onTogglePalette?: () => void;
  onToggleQueue?: () => void;
  onCreate?: () => void;
  onBack?: () => boolean;
}

export interface ShortcutsController {
  helpOpen: boolean;
  setHelpOpen: (open: boolean) => void;
}

/** The registry order shared by the number shortcuts and the help dialog. */
export function shortcutPages(implemented: ReadonlySet<NavigationPage>): RegistryItem<NavigationPage>[] {
  return navigationRegistry.enabled({}).filter((item) => implemented.has(item.id));
}

export function assistantShortcut(t: (key: string) => string): string[] {
  const { ctrlKey, shiftKey, key } = assistantBinding;
  const keys = [];
  if (ctrlKey) keys.push(t("shell:shortcuts.keys.ctrl"));
  if (shiftKey) keys.push(t("shell:shortcuts.keys.shift"));
  return [...keys, key.toUpperCase()];
}

function digitShortcut(event: KeyboardEvent): number | undefined {
  if (event.shiftKey) return undefined;
  if (event.key.length === 1 && event.key >= "1" && event.key <= "7") return Number(event.key);
  // Layouts such as AZERTY report "&" for Ctrl+1. The physical digit is the
  // shortcut's identity, so fall back to event.code.
  const code = /^(?:Digit|Numpad)([1-7])$/.exec(event.code);
  return code ? Number(code[1]) : undefined;
}

function isComma(event: KeyboardEvent): boolean {
  return !event.shiftKey && (event.key === "," || event.code === "Comma");
}

function matchesKey(event: KeyboardEvent, key: string): boolean {
  return event.key.toLowerCase() === key || event.code === `Key${key.toUpperCase()}`;
}

export function useShortcuts(options: UseShortcutsOptions): ShortcutsController {
  const [helpOpen, setHelpOpen] = useState(false);
  const optionsRef = useRef(options);
  useEffect(() => { optionsRef.current = options; });

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (event.defaultPrevented || event.metaKey || event.isComposing || event.keyCode === 229) return;
      const { navigate, implemented, onOpenAssistant, onTogglePalette, onToggleQueue, onCreate, onBack } = optionsRef.current;
      // A setup card that is only fading out no longer owns the keyboard.
      const modal = document.querySelector("dialog[open]:not(.vx-command-palette), .vx-tour[data-present='true']");
      const drawer = document.querySelector(".vx-detail-drawer-layer[data-state='open']");
      const assistant = event.ctrlKey === assistantBinding.ctrlKey && event.shiftKey === assistantBinding.shiftKey
        && matchesKey(event, assistantBinding.key);
      const palette = event.ctrlKey && !event.shiftKey && (matchesKey(event, "k") || matchesKey(event, "p"));
      const paletteAction = assistant ? onOpenAssistant ?? onTogglePalette : palette ? onTogglePalette : undefined;
      if (!event.altKey && paletteAction) {
        event.preventDefault();
        if (!event.repeat && !modal) paletteAction();
        return;
      }
      if (event.repeat) return;
      if (event.ctrlKey && !event.altKey && !event.shiftKey && matchesKey(event, "j") && onToggleQueue) {
        event.preventDefault();
        if (!modal && !drawer) onToggleQueue();
        return;
      }
      const dialog = document.querySelector("dialog[open]");
      if (event.ctrlKey && !event.altKey && !event.shiftKey && matchesKey(event, "f")) {
        // Multiple dialogs can be open, for example a version list over project details.
        // Keep Find in the one that owns the keyboard, even when it has no search.
        const scope = dialog || modal ? document.activeElement?.closest("dialog[open]") : drawer ?? document.querySelector("main");
        if (!scope) return;
        const search = [...scope.querySelectorAll<HTMLInputElement>('input[type="search"]')].find(input =>
          input.closest("dialog") === scope.closest("dialog") && !input.matches(":disabled") && isVisible(input));
        if (!search) return;
        event.preventDefault();
        search.focus();
        return;
      }
      if (dialog || modal) {
        if (event.ctrlKey && !event.altKey && event.key === "Enter") {
          const focus = document.activeElement;
          const owner = focus?.closest("dialog[open]");
          const form = focus instanceof HTMLButtonElement || focus instanceof HTMLInputElement
            ? focus.form : focus?.closest("form");
          if (!form || !owner || form.closest("dialog") !== owner || !isVisible(form)
            || !(focus instanceof HTMLElement) || !isVisible(focus)) return;
          const submit = Array.from(form.elements).find((element): element is HTMLButtonElement => {
            if (!(element instanceof HTMLButtonElement) || element.type !== "submit"
              || element.matches(":disabled") || element.closest("dialog") !== owner) return false;
            // Login uses an implicit submit button inside the active form.
            return isVisible(element) || (element.classList.contains("sr-only") && !element.hidden
              && !element.inert && !!element.parentElement && isVisible(element.parentElement));
          });
          if (submit) {
            event.preventDefault();
            form.requestSubmit(submit);
          }
        }
        return;
      }

      if (!event.ctrlKey && !event.shiftKey && (event.key === "Escape" && !event.altKey
        || event.altKey && event.key === "ArrowLeft")) {
        if (onBack?.()) event.preventDefault();
        else if (event.altKey && drawer && window.history.state?.vxDrawerSession) {
          event.preventDefault();
          window.history.back();
        }
        return;
      }
      if (event.altKey) return;

      const textEntry = isTextEntry(event.target);

      if (event.ctrlKey) {
        const digit = digitShortcut(event);
        if (digit !== undefined) {
          if (textEntry || drawer) return;
          const page = navigationRegistry.ids()[digit - 1];
          if (!page || !implemented.has(page)) return;
          event.preventDefault();
          navigate(page);
          return;
        }
        if (isComma(event)) {
          if (textEntry || drawer || !implemented.has("settings")) return;
          event.preventDefault();
          navigate("settings");
          return;
        }
        if (!event.shiftKey && matchesKey(event, "n") && !textEntry && !drawer && onCreate) {
          event.preventDefault();
          onCreate();
          return;
        }
        if (!event.shiftKey && matchesKey(event, "s")) {
          const form = (drawer ?? document.querySelector("main"))?.querySelector<HTMLFormElement>(
            "form:has(.vx-detail-savebar__status:not(:empty))",
          );
          if (form && isVisible(form)) {
            event.preventDefault();
            form.requestSubmit();
          }
          return;
        }
        return;
      }

      if (textEntry) return;
      if (event.key === "?" || event.key === "F1") {
        event.preventDefault();
        setHelpOpen(true);
      }
    }

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  return { helpOpen, setHelpOpen };
}
