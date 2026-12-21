import { useLayoutEffect, useSyncExternalStore, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { LumenMark } from "../../components/ui/LumenStar";
import { MarkdownText } from "../../components/ui/MarkdownText";

// Only this message subscribes to every snapshot. Do not re-render the whole
// conversation on each provider event or append provisional text to history.
export function createLiveAnswer() {
  const controller = new AbortController();
  let text = "";
  const listeners = new Set<() => void>();
  return {
    signal: controller.signal,
    stop: () => controller.abort(),
    read: () => text,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    show(next: string) {
      if (controller.signal.aborted || text === next) return;
      text = next;
      listeners.forEach(listener => listener());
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
  useLayoutEffect(() => {
    const el = transcript.current;
    if (el && atLatest.current) el.scrollTop = el.scrollHeight;
  }, [text, transcript, atLatest]);

  // Keep provisional links inert and announce only the authoritative reply.
  if (!text) return null;
  return (
    <article className="vx-assistant-message vx-assistant-message--assistant" data-answer-preview="" inert aria-hidden="true">
      <span className="vx-assistant-avatar"><LumenMark activity="writing" /></span>
      <div className="vx-assistant-message__content">
        <span className="vx-assistant-message__role">{t("shell:assistant.roleAssistant")}</span>
        <MarkdownText text={text} headingLevel={2} lineBreaks
          className="vx-assistant-message__body vx-assistant-message__body--markdown" />
      </div>
    </article>
  );
}
