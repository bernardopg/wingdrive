import {
	CheckCircle,
	Circle,
	CircleDashed,
	CircleHalf,
	Clock,
} from "@phosphor-icons/react";
import clsx from "clsx";

import type { TaskStatus } from "./types";

const config: Record<
	TaskStatus,
	{ icon: React.ElementType; weight: "fill" | "bold"; color: string }
> = {
	done: { icon: CheckCircle, weight: "fill", color: "text-status-success" },
	in_progress: { icon: CircleHalf, weight: "fill", color: "text-status-info" },
	ready: { icon: Circle, weight: "fill", color: "text-link" },
	pending_approval: { icon: Clock, weight: "fill", color: "text-status-warning" },
	backlog: { icon: CircleDashed, weight: "bold", color: "text-symbol" },
};

export interface TaskStatusIconProps {
	status: TaskStatus;
	size?: number;
	className?: string;
}

export function TaskStatusIcon({ status, size = 16, className }: TaskStatusIconProps) {
	const { icon: Icon, weight, color } = config[status];
	return (
		<Icon
			size={size}
			weight={weight}
			className={clsx(color, className)}
		/>
	);
}
