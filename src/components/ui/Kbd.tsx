import type { HTMLAttributes, ReactNode } from "react";
import { cn } from "../../lib/utils";
import "./badge.css";

export interface KbdProps extends Omit<HTMLAttributes<HTMLElement>, "children"> {
  children: ReactNode;
  className?: string;
}

export function Kbd({ children, className, ...rest }: KbdProps) {
  return (
    <kbd {...rest} className={cn("vx-kbd", className)}>
      {children}
    </kbd>
  );
}
