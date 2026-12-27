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

export type ConversationVisual = "active" | "pending" | "out" | "in" | "hidden";

export interface ConversationSwitch {
  kind: "idle" | "out" | "in";
  from: number | null;
  to: number;
  direction: 1 | -1;
  token: number;
}

function switchDirection(threads: readonly { id: number }[], from: number, to: number): 1 | -1 {
  const before = threads.findIndex(item => item.id === from);
  const after = threads.findIndex(item => item.id === to);
  if (before >= 0 && after >= 0 && before !== after) return after > before ? 1 : -1;
  return to > from ? 1 : -1;
}

/** One sequential handover per tab switch: the old content leaves fully before the new one enters. */
export function useConversationSwitch(selected: number, threads: readonly { id: number }[]) {
  const { tier } = useMotionTier();
  const [transition, setTransition] = useState<ConversationSwitch>(() => ({
    kind: "idle", from: null, to: selected, direction: 1, token: 0,
  }));
  let current = transition;
  if (selected !== transition.to) {
    const direction = switchDirection(threads, transition.to, selected);
    const visible = transition.kind === "out" ? transition.from : transition.to;
    const exists = (id: number | null) => id !== null && threads.some(item => item.id === id);
    const token = transition.token + 1;
    if (tier !== "full") {
      current = { kind: "idle", from: null, to: selected, direction, token };
    } else if (visible !== null && visible !== selected && exists(visible)) {
      current = { kind: "out", from: visible, to: selected, direction, token };
    } else {
      current = { kind: "in", from: exists(transition.from) ? transition.from : null, to: selected, direction, token };
    }
  } else if (tier !== "full" && transition.kind !== "idle") {
    current = { kind: "idle", from: null, to: selected, direction: transition.direction, token: transition.token + 1 };
  }
  useLayoutEffect(() => {
    if (current === transition) return;
    setTransition(current);
  }, [current, transition]);
  useLayoutEffect(() => {
    if (current.kind === "idle" || tier !== "full") return;
    const token = current.token;
    const kind = current.kind;
    const timer = window.setTimeout(() => {
      setTransition(previous => {
        if (previous.token !== token || previous.kind !== kind) return previous;
        return kind === "out"
          ? { ...previous, kind: "in" }
          : { ...previous, kind: "idle", from: null };
      });
    }, kind === "out" ? MOTION.duration.exit * 1000 : MOTION.launch.inMs);
    return () => window.clearTimeout(timer);
  }, [current.kind, current.token, tier]);
  return current;
}

export function conversationVisual(transition: ConversationSwitch, id: number): ConversationVisual {
  if (id === transition.to) {
    if (transition.kind === "out") return "pending";
    if (transition.kind === "in") return "in";
    return "active";
  }
  if (transition.kind === "out" && id === transition.from) return "out";
  return "hidden";
}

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
  instanceId?: string;
  target?: string;
}

function blank(id: number): Thread {
  return { id, title: "", service: "", phase: null, occupied: false, locked: false, switching: false };
}

export function useConversations(open: boolean, request: LumenWakeRequest | null | undefined,
  restored: number[], onRemove: (id: number) => void) {
  const [threads, setThreads] = useState<Thread[]>(() => restored.length
    ? restored.slice(0, MAX_THREADS).map(id => ({ ...blank(id), occupied: true })) : [blank(1)]);
  const [selected, select] = useState(threads[0].id);
  const [address, setAddress] = useState<{ request: number; thread: number }>();
  const sequence = useRef(Math.max(1, ...restored));
  const liveIds = useRef(new Set(threads.map(item => item.id)));
  const current = threads.find(item => item.id === selected)!;
  const full = threads.length >= MAX_THREADS;
  const switching = threads.some(item => item.switching);
  const create = useCallback(() => {
    const thread = blank(++sequence.current);
    liveIds.current.add(thread.id);
    setThreads(list => [...list, thread]);
    select(thread.id);
  }, []);
  const report = useCallback((id: number, info: ThreadSummary) => {
    setThreads(list => list.map(item => item.id !== id ? item : {
      ...item, ...info, ...(item.occupied && !info.occupied ? { instanceId: undefined, target: undefined } : {}),
    }));
  }, []);
  const returnFocus = useRef<HTMLDialogElement | null>(null);
  useLayoutEffect(() => {
    const dialog = returnFocus.current;
    returnFocus.current = null;
    if (!dialog?.open) return;
    const field = dialog.querySelector<HTMLTextAreaElement>(".vx-threads__slot:not([inert]) textarea:not(:disabled)");
    (field ?? dialog.querySelector<HTMLElement>(".vx-threads__slot:not([inert]) [role=log]") ?? dialog)
      .focus({ preventScroll: true });
  }, [threads.length]);
  const remove = (id: number, trigger?: HTMLButtonElement) => {
    const index = threads.findIndex(item => item.id === id);
    const item = threads[index];
    if (!item || item.locked || item.phase || switching || threads.length === 1) return;
    if (threads.length === 2 && trigger && document.activeElement === trigger) {
      returnFocus.current = trigger.closest("dialog");
    }
    if (id === selected) select((threads[index + 1] ?? threads[index - 1]).id);
    liveIds.current.delete(id);
    onRemove(id);
    setThreads(list => list.filter(item => item.id !== id));
  };

  // Address each request about an instance exactly once. Never replace a user's draft,
  // an approval or a diagnosis for a different instance when the deck fills.
  const addressed = request?.instanceId ? request : null;
  const destination = addressed && address?.request === addressed.id ? address.thread : undefined;
  const matching = addressed && threads.find(item => item.instanceId === addressed.instanceId);
  const free = !current.occupied ? current : threads.find(item => !item.occupied);
  const held = Boolean(addressed && !destination && !matching && !free && full);
  useLayoutEffect(() => {
    if (!open || !addressed || destination || switching || held) return;
    // A crash check waits for the current reply. A question the player asked for does not.
    if (addressed.crashInstanceId && (current.locked || current.phase)) return;
    // Deliver the wake after mount so Strict Mode's effect cleanup cannot cancel it.
    const thread = matching ?? free;
    if (!thread) {
      create();
      return;
    }
    const id = thread.id;
    setAddress({ request: addressed.id, thread: id });
    setThreads(list => list.map(item => item.id !== id ? item : {
      ...item, instanceId: addressed.instanceId, target: addressed.instanceName,
    }));
    select(id);
  }, [open, addressed, destination, switching, held, current.locked, current.phase, matching, free, create]);
  return {
    threads, selected, current, full, held, switching, report, remove,
    // Motion keeps a closing tab in the rail until its exit completes.
    select: (id: number) => { if (liveIds.current.has(id)) select(id); },
    add: () => { if (!full && !switching) create(); },
    wake: addressed && destination !== selected ? null : request,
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
        onClick={event => deck.remove(selected, event.currentTarget)} />
      {held && <small role="status">{t("shell:assistant.threads.held")}</small>}
    </div>
  );
}
