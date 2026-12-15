import type { CSSProperties } from "react";

export interface SetupProgressStep {
  id: string;
  label: string;
}

/**
 * The setup's way through: one solid track with a pixel square for each step.
 * The filled part reaches the step on screen; a step already seen can be
 * opened again from its square, the ones ahead cannot.
 */
export function SetupProgress({
  steps,
  current,
  reached,
  label,
  onSelect,
}: {
  steps: readonly SetupProgressStep[];
  current: number;
  /** The furthest step opened so far. */
  reached: number;
  label: string;
  onSelect: (index: number) => void;
}) {
  const span = Math.max(1, steps.length - 1);
  return (
    <nav
      className="vx-setup-progress"
      aria-label={label}
      style={{ "--setup-steps": steps.length, "--setup-reach": current / span } as CSSProperties}
    >
      <span className="vx-setup-progress__track" aria-hidden="true">
        <span className="vx-setup-progress__fill" />
      </span>
      <ol className="vx-setup-progress__stops">
        {steps.map((step, index) => {
          const state = index < current ? "done" : index === current ? "current" : index <= reached ? "seen" : "ahead";
          const content = (
            <>
              <span className="vx-setup-progress__mark" aria-hidden="true" />
              <span className="vx-setup-progress__label">{step.label}</span>
            </>
          );
          return (
            <li key={step.id} className="vx-setup-progress__stop" data-state={state}>
              {state === "done" || state === "seen" ? (
                <button type="button" className="vx-setup-progress__target" onClick={() => onSelect(index)}>
                  {content}
                </button>
              ) : (
                <span className="vx-setup-progress__target" aria-current={state === "current" ? "step" : undefined}>
                  {content}
                </span>
              )}
            </li>
          );
        })}
      </ol>
    </nav>
  );
}
