import { useLayoutEffect, useRef, useSyncExternalStore, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { LumenMark } from "../../components/ui/LumenStar";
import { MarkdownText } from "../../components/ui/MarkdownText";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";

// Each event replaces the entire preview. Coalesce a burst on a fixed deadline
// so even a continuous stream cannot postpone the next readable fragment.
export function createLiveAnswer(onWriting: (writing: boolean) => void) {
  const controller = new AbortController();
  let text = "";
  let pending = "";
  let timer: number | undefined;
  const listeners = new Set<() => void>();

  function publish() {
    timer = undefined;
    if (controller.signal.aborted || text === pending) return;
    const phaseChanged = Boolean(text) !== Boolean(pending);
    text = pending;
    if (phaseChanged) onWriting(Boolean(text));
    listeners.forEach(listener => listener());
  }

  return {
    signal: controller.signal,
    stop() {
      window.clearTimeout(timer);
      controller.abort();
    },
    read: () => text,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    show(next: string) {
      if (controller.signal.aborted || pending === next) return;
      pending = next;
      // Show a substantial first snapshot immediately. A retraction or a tool
      // boundary must also take effect before any buffered words can appear.
      const firstFragment = !text && timer === undefined && next.length >= 4;
      if (!next || !next.startsWith(text) || firstFragment) {
        window.clearTimeout(timer);
        publish();
      } else {
        timer ??= window.setTimeout(publish, MOTION.duration.content * 1000);
      }
    },
  };
}

// Range offsets and textContent both count UTF-16 units. Leave the Markdown
// tree intact, including code, links, table cells and the user's selection.
function fadeAppend(body: HTMLElement, offset: number, duration: number) {
  if (typeof CSS === "undefined" || !CSS.highlights || typeof Highlight === "undefined" || !body.animate) return;
  const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const length = (node as Text).length;
    if (offset >= length) {
      offset -= length;
      continue;
    }
    const range = document.createRange();
    range.selectNodeContents(body);
    range.setStart(node, offset);
    const name = "vx-text-reveal";
    const highlight = CSS.highlights.get(name) ?? new Highlight();
    highlight.add(range);
    CSS.highlights.set(name, highlight);
    const fade = body.animate(
      [{ "--reveal-ink": "32%" }, { "--reveal-ink": "100%" }],
      { duration, easing: `cubic-bezier(${MOTION.ease.join(",")})` },
    );
    const release = () => {
      highlight.delete(range);
      if (!highlight.size && CSS.highlights.get(name) === highlight) CSS.highlights.delete(name);
    };
    fade.onfinish = release;
    return () => {
      fade.cancel();
      release();
    };
  }
}

export function LiveAnswer({ answer, transcript, atLatest }: {
  answer: ReturnType<typeof createLiveAnswer>;
  transcript: RefObject<HTMLDivElement | null>;
  atLatest: RefObject<boolean>;
}) {
  const { t } = useTranslation();
  const text = useSyncExternalStore(answer.subscribe, answer.read);
  const { tier } = useMotionTier();
  const content = useRef<HTMLDivElement>(null);
  const previous = useRef("");

  useLayoutEffect(() => {
    const body = content.current?.querySelector<HTMLElement>(".vx-markdown");
    if (!body) return;
    const before = previous.current;
    const visible = body.textContent ?? "";
    previous.current = visible;
    // A closing Markdown delimiter can reinterpret earlier text. In that
    // case keep it all steady instead of replaying an entrance on old words.
    if (tier === "none" || visible === before || !visible.startsWith(before)) return;
    return fadeAppend(body, before.length, MOTION.duration[tier === "full" ? "enter" : "content"] * 1000);
  }, [text, tier]);

  useLayoutEffect(() => {
    const el = transcript.current;
    if (el && atLatest.current) el.scrollTop = el.scrollHeight;
  }, [text, transcript, atLatest]);

  // Keep provisional links inert and announce only the authoritative reply.
  if (!text) return null;
  return (
    <article className="vx-assistant-message vx-assistant-message--assistant" data-answer-preview="" inert aria-hidden="true">
      <span className="vx-assistant-avatar"><LumenMark activity="writing" /></span>
      <div className="vx-assistant-message__content" ref={content}>
        <span className="vx-assistant-message__role">{t("shell:assistant.roleAssistant")}</span>
        <MarkdownText text={text} headingLevel={2} lineBreaks
          className="vx-assistant-message__body vx-assistant-message__body--markdown" />
      </div>
    </article>
  );
}
