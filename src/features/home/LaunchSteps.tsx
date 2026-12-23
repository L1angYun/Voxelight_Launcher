import { CircleX } from "lucide-react";
import { useLayoutEffect, useRef, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { launchRoute } from "../../lib/launchProgress";

type Step = ReturnType<typeof launchRoute>[number];

/**
 * The way to the game: the current step's name with the next ones behind it,
 * and one block per step. The current block fills with its own share of the
 * launch; a finished one is set down. `fraction` is the whole launch, 0 to 1.
 */
export function LaunchSteps({ current, failed, checkAccount, fraction = 0 }: {
  current: Step;
  failed: boolean;
  checkAccount: boolean;
  fraction?: number;
}) {
  const { t } = useTranslation();
  const steps = launchRoute(checkAccount || current === "account");
  const index = steps.indexOf(current);
  const names = useRef<HTMLOListElement>(null);
  const starting = current === "starting" && !failed;
  const share = starting || failed ? 1 : Math.max(0, Math.min(1, fraction * (steps.length - 1) - index));
  const stateOf = (i: number) => i < index ? "past" : i > index ? "pending" : failed ? "failed" : "active";

  // The names glide until the current one stands at the start of the row. Its
  // place depends on the language, the font and the text size.
  useLayoutEffect(() => {
    const list = names.current;
    if (!list) return;
    const place = () => {
      const name = list.children[index] as HTMLElement | undefined;
      if (name) list.style.setProperty("--step-offset", `${-name.offsetLeft}px`);
    };
    place();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(place);
    for (const name of list.children) observer.observe(name);
    return () => observer.disconnect();
  }, [index, steps]);

  return (
    <div className="vx-launch-steps" data-starting={starting || undefined}>
      <div className="vx-launch-steps__route">
        <ol ref={names} aria-label={t("home:progress")}>
          {steps.map((step, i) => (
            <li key={step} data-launch-step={step} data-state={stateOf(i)} aria-current={i === index ? "step" : undefined}>
              {i === index && failed ? <CircleX aria-hidden="true" /> : null}
              {t(`home:launchSteps.${step}`)}
            </li>
          ))}
        </ol>
      </div>
      <span className="vx-launch-steps__blocks" aria-hidden="true">
        {steps.map((step, i) => (
          <span key={step} className="vx-launch-steps__block" data-state={stateOf(i)}
            data-waiting={i === index && share === 0 ? "" : undefined}
            style={{ "--step-index": i, "--step-fill": i < index ? 1 : i === index ? share : 0 } as CSSProperties} />
        ))}
      </span>
    </div>
  );
}
