import { useLayoutEffect, useRef, useSyncExternalStore, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { LumenMark } from "../../components/ui/LumenStar";
import { MarkdownText } from "../../components/ui/MarkdownText";
import { createInkTrail } from "./streamInk";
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
    ink: createInkTrail(),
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

export function LiveAnswer({ answer, transcript, atLatest }: {
  answer: ReturnType<typeof createLiveAnswer>;
  transcript: RefObject<HTMLDivElement | null>;
  atLatest: RefObject<boolean>;
}) {
  const { t } = useTranslation();
  const text = useSyncExternalStore(answer.subscribe, answer.read);
  const { tier } = useMotionTier();
  const content = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const body = content.current?.querySelector<HTMLElement>(".vx-markdown");
    return answer.ink.update(body ?? undefined, tier);
  }, [answer, text, tier]);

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
        <MarkdownText text={text} headingLevel={2} lineBreaks streaming
          className="vx-assistant-message__body vx-assistant-message__body--markdown" />
      </div>
    </article>
  );
}
