import { cn } from "../../lib/utils";
import { Segmented, type SegmentedProps } from "./Segmented";

export function RailNav<Value extends string>({ fill = true, className, ...props }: Omit<SegmentedProps<Value>, "semantic">) {
  return <Segmented {...props} fill={fill} semantic="nav" orientation="vertical" className={cn("vx-rail-nav", className)} />;
}
