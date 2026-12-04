import { createContext, useContext, useEffect, useRef } from "react";

/**
 * The instance drawer closes and switches instances without leaving the page,
 * so the page-level leave guard never sees it. A detail section with unsaved
 * edits registers here, and the drawer asks before it closes or switches.
 */
type DiscardRegistration = { dirty: () => boolean; confirm: () => Promise<boolean> };

export interface InstanceDiscardGuard {
  register: (registration: DiscardRegistration) => () => void;
  isDirty: () => boolean;
  /** True at once when nothing is dirty; otherwise the user's answer. */
  confirm: () => true | Promise<boolean>;
}

export function createInstanceDiscardGuard(): InstanceDiscardGuard {
  const registrations = new Set<DiscardRegistration>();
  let pending: Promise<boolean> | undefined;
  return {
    register(registration) {
      registrations.add(registration);
      return () => { registrations.delete(registration); };
    },
    isDirty: () => [...registrations].some((registration) => registration.dirty()),
    confirm() {
      if (pending) return pending;
      const dirty = [...registrations].filter((registration) => registration.dirty());
      if (!dirty.length) return true;
      pending = (async () => {
        for (const registration of dirty) {
          if (!await registration.confirm()) return false;
        }
        return true;
      })().finally(() => { pending = undefined; });
      return pending;
    },
  };
}

export const InstanceDiscardGuardContext = createContext<InstanceDiscardGuard | null>(null);

/** Register unsaved edits for as long as the section is mounted. */
export function useInstanceDiscardCheck(dirty: boolean, confirm: () => Promise<boolean>): void {
  const guard = useContext(InstanceDiscardGuardContext);
  const dirtyRef = useRef(dirty);
  dirtyRef.current = dirty;
  const confirmRef = useRef(confirm);
  confirmRef.current = confirm;
  useEffect(() => guard?.register({
    dirty: () => dirtyRef.current,
    confirm: () => confirmRef.current(),
  }), [guard]);
}
