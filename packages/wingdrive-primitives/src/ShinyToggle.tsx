import { motion } from "framer-motion";
import { type ReactNode } from "react";

interface ShinyToggleOption<T extends string> {
	value: T;
	label: ReactNode;
	count?: number;
}

interface ShinyToggleProps<T extends string> {
	value: T;
	onChange: (value: T) => void;
	options: ShinyToggleOption<T>[];
	className?: string;
}

export function ShinyToggle<T extends string>({
	value,
	onChange,
	options,
	className = "",
}: ShinyToggleProps<T>) {
	return (
		<div
			className={`inline-flex gap-1 rounded-full border border-app-line bg-app-box p-1 ${className}`}
		>
			{options.map((option) => (
				<button
					key={option.value}
					type="button"
					aria-pressed={value === option.value}
					onClick={() => onChange(option.value)}
					className="focus-visible:ring-2 focus-visible:ring-accent relative rounded-full px-3 py-1.5 text-sm font-medium transition-colors"
				>
					{value === option.value && (
						<motion.div
							layoutId="shinyToggleActive"
							className="absolute inset-0 rounded-full border-2 border-accent-faint/40 bg-accent shadow-[0_0_0.75rem_color-mix(in_srgb,var(--color-accent)_30%,transparent)]"
							transition={{
								type: "spring",
								bounce: 0.2,
								duration: 0.6,
							}}
						/>
					)}
					<span
						className={`relative ${value === option.value ? "text-accent-ink" : "text-ink-dull"}`}
					>
						{option.label}
						{option.count !== undefined && ` (${option.count})`}
					</span>
				</button>
			))}
		</div>
	);
}
