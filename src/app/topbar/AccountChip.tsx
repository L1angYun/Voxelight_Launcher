import { lazy, Suspense, useId, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { useTranslation } from "react-i18next";
import { PlayerAvatar } from "../../components/PlayerAvatar";
import { Button } from "../../components/ui/Button";
import { StatusMark } from "../../components/ui/StatusMark";
import { ICON } from "../../design/icons";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";

const loadAccountPopover = () => import("./AccountPopover");
const AccountPopover = lazy(() => loadAccountPopover().then(module => ({ default: module.AccountPopover })));
// Load the popover chunk when the app is idle, so the first open shows at once
// instead of after the chunk arrives (about 350 ms on a cold production start).
if (typeof window !== "undefined") {
  const idle = (window as Window & { requestIdleCallback?: (cb: () => void, opts?: { timeout?: number }) => number }).requestIdleCallback;
  if (idle) idle(() => void loadAccountPopover().catch(() => {}), { timeout: 4000 });
  else window.setTimeout(() => void loadAccountPopover().catch(() => {}), 2000);
}

export function AccountChip({ name, skinUrl, renewalNeeded, selected, onOpen }: {
  name?: string;
  skinUrl?: string | null;
  renewalNeeded?: boolean;
  selected: boolean;
  onOpen: () => void;
}) {
  const { t } = useTranslation();
  const { tier } = useMotionTier();
  const anchorRef = useRef<HTMLButtonElement>(null);
  const id = useId();
  const [open, setOpen] = useState(false);
  const [used, setUsed] = useState(false);
  const account = name ? t("shell:topbar.account", { name }) : t("common:navigation.accounts");
  const label = renewalNeeded ? `${account}. ${t("shell:topbar.signInAgain")}` : account;
  return <>
    <Button ref={anchorRef} className="vx-bar-control vx-topbar__account" variant="ghost" data-layer="accounts" data-tour-anchor="accounts"
      aria-label={label} aria-current={selected ? "page" : undefined} aria-keyshortcuts="Control+7" title={label}
      aria-haspopup="dialog" aria-expanded={open} aria-controls={open ? id : undefined}
      onClick={() => { setUsed(true); setOpen(current => !current); }}>
      <span className="vx-topbar__avatar" aria-hidden="true">
        {tier === "none" ? <span><PlayerAvatar size={ICON.lg} skinUrl={skinUrl} username={name} /></span> :
          <AnimatePresence initial={false}>
            <motion.span key={name} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0, transition: { duration: MOTION.duration.exit } }}
              transition={{ duration: MOTION.duration.content, ease: MOTION.ease }}>
              <PlayerAvatar size={ICON.lg} skinUrl={skinUrl} username={name} />
            </motion.span>
          </AnimatePresence>}
      </span>
      <span className="vx-topbar__marker vx-topbar__marker-motion" data-visible={Boolean(renewalNeeded)} aria-hidden="true">
        <StatusMark state="warn" size="sm" />
      </span>
    </Button>
    {used ? <Suspense fallback={null}>
      <AccountPopover anchorRef={anchorRef} id={id} open={open} onOpenChange={setOpen} onManage={onOpen} renewalNeeded={renewalNeeded} />
    </Suspense> : null}
  </>;
}
