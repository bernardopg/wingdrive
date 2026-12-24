"use client";

import { Check } from "@phosphor-icons/react";
import * as CheckboxPrimitive from "@radix-ui/react-checkbox";
import { cva, type VariantProps } from "class-variance-authority";
import clsx from "clsx";
import { type ComponentProps, forwardRef, useId } from "react";

const styles = cva(
	[
		"form-check-input float-left mr-2 mt-1 size-4 appearance-none rounded-sm border border-app-line bg-app-input bg-contain bg-center bg-no-repeat align-top transition duration-200",
		"checked:border-accent checked:bg-accent checked:hover:bg-accent/80 focus-visible:ring-2 focus-visible:ring-accent",
	],
	{ variants: {} },
);

export interface CheckBoxProps
	extends ComponentProps<"input">,
		VariantProps<typeof styles> {}

export const CheckBox = forwardRef<HTMLInputElement, CheckBoxProps>(
	({ className, ...props }, ref) => (
		<input
			{...props}
			type="checkbox"
			ref={ref}
			className={styles({ className })}
		/>
	),
);

CheckBox.displayName = "CheckBox";

export interface RadixCheckboxProps
	extends ComponentProps<typeof CheckboxPrimitive.Root> {
	label?: string;
	labelClassName?: string;
}

export const RadixCheckbox = ({
	className,
	labelClassName,
	label,
	...props
}: RadixCheckboxProps) => {
	const generated = useId();
	const id=props.id ?? generated;
	return (
	<div className={clsx("flex items-center", className)}>
		<CheckboxPrimitive.Root
			className="flex size-[15px] shrink-0 items-center justify-center rounded-[4px] focus-visible:ring-2 focus-visible:ring-accent border border-app-line bg-app-selected radix-state-checked:bg-accent"
			{...props}
			id={id}
		>
			<CheckboxPrimitive.Indicator className="text-accent-ink">
				<Check weight="bold" size={12} />
			</CheckboxPrimitive.Indicator>
		</CheckboxPrimitive.Root>
		{label && (
			<label
				className={clsx("ml-2 text-sm font-medium", labelClassName)}
				htmlFor={id}
			>
				{label}
			</label>
		)}
	</div>
);
};

export const CheckboxRoot = CheckboxPrimitive.Root;
export const CheckboxIndicator = CheckboxPrimitive.Indicator;
