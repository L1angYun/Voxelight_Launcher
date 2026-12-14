import type { ReactNode, Ref } from "react";
import { cn } from "../../lib/utils";
import "./section-heading.css";

export interface SectionHeadingProps {
  title: ReactNode;
  count?: ReactNode;
  description?: ReactNode;
  actions?: ReactNode;
  as?: "h2" | "h3" | "h4" | "legend" | "div";
  rule?: "none" | "below";
  variant?: "default" | "overline";
  /** The title is a name (a folder, a loader): an overline shows it as written, not in capitals. */
  keepCase?: boolean;
  id?: string;
  className?: string;
  /** The heading's box (not for a legend). */
  ref?: Ref<HTMLDivElement>;
}

/** Section header with optional count, description, trailing actions, and bottom rule.
 * `default` is the section title; `overline` is the small rail/group label.
 * Sibling sections in one column share one variant. */
export function SectionHeading({
  title,
  count,
  description,
  actions,
  as = "h2",
  rule = "none",
  variant = "default",
  keepCase = false,
  id,
  className,
  ref,
}: SectionHeadingProps) {
  const hasCount = count !== undefined && count !== null && count !== false;
  const hasDescription = description !== undefined && description !== null && description !== false;
  const hasActions = actions !== undefined && actions !== null && actions !== false;

  if (as === "legend") {
    return (
      <legend
        id={id}
        className={cn("vx-section-heading", className)}
        data-rule={rule}
        data-variant={variant}
        data-keep-case={keepCase || undefined}
      >
        <span className="vx-section-heading__row">
          <span className="vx-section-heading__title-group">
            <span className="vx-section-heading__title">{title}</span>
            {hasCount ? <span className="vx-section-heading__count">{count}</span> : null}
          </span>
          {hasActions ? <span className="vx-section-heading__actions">{actions}</span> : null}
        </span>
        {hasDescription ? (
          <span className="vx-section-heading__description">{description}</span>
        ) : null}
      </legend>
    );
  }

  const Tag = as;
  return (
    <div
      ref={ref}
      className={cn("vx-section-heading", className)}
      data-rule={rule}
      data-variant={variant}
      data-keep-case={keepCase || undefined}
    >
      <div className="vx-section-heading__row">
        <div className="vx-section-heading__title-group">
          <Tag id={id} className="vx-section-heading__title">
            {title}
          </Tag>
          {hasCount ? <span className="vx-section-heading__count">{count}</span> : null}
        </div>
        {hasActions ? <div className="vx-section-heading__actions">{actions}</div> : null}
      </div>
      {hasDescription ? <p className="vx-section-heading__description">{description}</p> : null}
    </div>
  );
}
