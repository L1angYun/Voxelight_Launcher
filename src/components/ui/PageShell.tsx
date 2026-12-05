import { useContext, type HTMLAttributes, type ReactNode, type Ref } from "react";
import { ArrowLeft } from "lucide-react";
import { PageBackContext } from "../../app/navigation";
import { cn } from "../../lib/utils";
import { IconButton } from "./Button";

export function PageShell({ className, children, ...props }: HTMLAttributes<HTMLDivElement>) {
  return <div {...props} className={cn("vx-page-shell", className)}>{children}</div>;
}

export function PageHeader({ title, description, actions, back, children, className, titleRef }: {
  title?: ReactNode; description?: ReactNode; actions?: ReactNode; children?: ReactNode;
  back?: ReactNode; className?: string; titleRef?: Ref<HTMLHeadingElement>;
}) {
  const layer = useContext(PageBackContext);
  const backControl = back ?? (layer ? <IconButton size="sm" label={layer.label}
    icon={<ArrowLeft />} onClick={layer.goBack} /> : null);
  return <header className={cn("vx-page-header", className)}>
    {title !== undefined ? <div className="vx-page-header__text">
      {backControl ? <div className="vx-page-header__title">
        {backControl}<h1 tabIndex={-1} ref={titleRef}>{title}</h1>
      </div> : <h1 tabIndex={-1} ref={titleRef}>{title}</h1>}
      {description ? <p>{description}</p> : null}
    </div> : null}
    {actions ? <div className="vx-page-header__actions">{actions}</div> : null}
    {children}
  </header>;
}
