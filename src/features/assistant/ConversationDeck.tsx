import { useCallback, useId, useLayoutEffect, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { useTranslation } from "react-i18next";
import { MessagesSquare, X } from "lucide-react";
import type { LumenWakeRequest } from "../../app/controller/LumenProvider";
import { IconButton } from "../../components/ui/Button";
import { StatusMark } from "../../components/ui/StatusMark";
import { MOTION, motionDuration } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";

// Rust has four live slots. Following up on a diagnosis needs a spare slot
// while the new session consumes the old read-only diagnosis.
const MAX_THREADS = 3;

export interface ThreadSummary {
  title: string;
  service: string;
  phase: "waiting" | "writing" | null;
  occupied: boolean;
  locked: boolean;
  switching: boolean;
}

interface Thread extends ThreadSummary {
  id: number;
  crashId?: string;
  target?: string;
}

function blank(id: number): Thread {
  return { id, title: "", service: "", phase: null, occupied: false, locked: false, switching: false };
}

export function useConversations(open: boolean, request?: LumenWakeRequest | null) {
  const [threads, setThreads] = useState<Thread[]>(() => [blank(1)]);
  const [selected, select] = useState(1);
  const [address, setAddress] = useState<{ request: number; thread: number }>();
  const sequence = useRef(1);
  const liveIds = useRef(new Set([1]));
  const current = threads.find(item => item.id === selected)!;
  const full = threads.length >= MAX_THREADS;
  const switching = threads.some(item => item.switching);
  const create = useCallback(() => {
    const thread = blank(++sequence.current);
    liveIds.current.add(thread.id);
    setThreads(list => [...list, thread]);
    select(thread.id);
    return thread.id;
  }, []);
  const report = useCallback((id: number, info: ThreadSummary) => {
    setThreads(list => list.map(item => item.id !== id ? item : {
      ...item, ...info, ...(item.occupied && !info.occupied ? { crashId: undefined, target: undefined } : {}),
    }));
  }, []);
  const remove = (id: number) => {
    const index = threads.findIndex(item => item.id === id);
    const item = threads[index];
    if (!item || item.locked || item.phase || switching || threads.length === 1) return;
    if (id === selected) select((threads[index + 1] ?? threads[index - 1]).id);
    liveIds.current.delete(id);
    setThreads(list => list.filter(item => item.id !== id));
  };

  // Address each automatic turn exactly once. Never replace a user's draft,
  // an approval or a diagnosis for a different instance when the deck fills.
  const crash = request?.autoSend && request.crashInstanceId ? request : null;
  const destination = crash && address?.request === crash.id ? address.thread : undefined;
  const matching = crash && threads.find(item => item.crashId === crash.crashInstanceId);
  const free = !current.occupied ? current : threads.find(item => !item.occupied);
  const held = Boolean(crash && !destination && !matching && !free && full);
  useLayoutEffect(() => {
    if (!open || !crash || destination || switching || held || current.locked || current.phase) return;
    const id = (matching || free)?.id ?? create();
    setAddress({ request: crash.id, thread: id });
    setThreads(list => list.map(item => item.id !== id ? item : {
      ...item, crashId: crash.crashInstanceId, target: crash.crashInstanceName,
    }));
    select(id);
  }, [open, crash, destination, switching, held, current.locked, current.phase, matching, free, create]);
  return {
    threads, selected, current, full, held, switching, report, remove,
    // Motion keeps a closing tab in the rail until its exit completes.
    select: (id: number) => { if (liveIds.current.has(id)) select(id); },
    add: () => { if (!full && !switching) create(); },
    wake: crash && destination !== selected ? null : request,
    blockProfileChange: threads.some(item => item.phase || item.locked || item.switching),
  };
}

export function ConversationTabs({ deck }: { deck: ReturnType<typeof useConversations> }) {
  const { t } = useTranslation();
  const { tier } = useMotionTier();
  const marker = useId();
  const bar = useRef<HTMLDivElement>(null);
  const duration = motionDuration(tier, "slow");
  const { threads, selected, current, held } = deck;
  if (threads.length === 1) return null;
  return (
    <div className="vx-threads">
      <div className="vx-threads__rail" ref={bar} role="tablist" aria-label={t("shell:assistant.threads.list")}
        onKeyDown={event => {
          const index = threads.findIndex(item => item.id === selected);
          const next = { ArrowLeft: index - 1, ArrowRight: index + 1, Home: 0, End: threads.length - 1 }[event.key];
          if (next == null || deck.switching) return;
          event.preventDefault();
          const dest = (next + threads.length) % threads.length;
          deck.select(threads[dest].id);
          bar.current?.querySelector<HTMLButtonElement>(`[data-thread="${threads[dest].id}"]`)?.focus();
        }}>
        <AnimatePresence initial={false}>
          {threads.map(item => {
            const active = selected === item.id;
            const label = item.target || item.title || t("shell:assistant.threads.untitled", { number: item.id });
            return <motion.button key={item.id} data-thread={item.id} type="button" role="tab" aria-selected={active}
              title={label} tabIndex={active ? 0 : -1} disabled={deck.switching}
              className="vx-threads__tab" layout={tier === "full" ? "position" : false}
              initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
              transition={{ duration, ease: MOTION.ease }} onClick={() => deck.select(item.id)}>
              {active && <motion.span className="vx-threads__marker" aria-hidden="true"
                layoutId={tier === "full" ? marker : undefined} transition={{ duration, ease: MOTION.ease }} />}
              {item.phase || item.locked
                ? <span role="img" aria-label={t(item.locked ? "shell:assistant.approvalTitle" : "shell:assistant.threads.working")}>
                  <StatusMark state={item.locked ? "warning" : "busy"} size="sm" /></span>
                : <MessagesSquare aria-hidden="true" />}
              <span className="vx-threads__name">{label}</span>
            </motion.button>;
          })}
        </AnimatePresence>
      </div>
      <IconButton label={t("shell:assistant.threads.close")} icon={<X />} size="sm"
        disabled={Boolean(current.phase || current.locked || deck.switching)}
        onClick={() => deck.remove(selected)} />
      {held && <small role="status">{t("shell:assistant.threads.held")}</small>}
    </div>
  );
}
