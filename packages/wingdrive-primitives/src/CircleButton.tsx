"use client";

import {cva, type VariantProps} from "class-variance-authority";
import clsx from "clsx";
import {forwardRef} from "react";

export const circleButtonStyles = cva(
	[
		"flex items-center justify-center",
		"backdrop-blur-xl transition-[background-color,border-color,color,transform]",
		"border border-app-line/50",
		"rounded-full",
		"focus-visible:ring-2 focus-visible:ring-accent active:scale-95",
	],
	{
		variants: {
			variant: {
				default:
					"bg-app-overlay/80 hover:bg-app-box hover:text-sidebar-ink",
				active: "bg-app-overlay",
				accent: "border-accent/30 bg-accent/20 text-link",
				solid:
					"border-app-line bg-app-box hover:bg-app-hover hover:text-ink",
			},
			size: {
				sm: "h-7 w-7",
				md: "h-8 w-8",
				lg: "h-9 w-9",
			},
			labeled: {true: "", false: ""},
		},
		compoundVariants: [
			{variant: "default", labeled: true, class: "text-sidebar-ink-dull"},
			{variant: "active", labeled: true, class: "text-sidebar-ink"},
			{variant: "solid", labeled: true, class: "text-ink-dull"},
			{variant: ["default", "solid"], labeled: false, class: "text-symbol"},
			{variant: "active", labeled: false, class: "text-symbol-active"},
		],
		defaultVariants: {
			variant: "default",
			size: "md",
			labeled: false,
		},
	},
);

export interface CircleButtonProps
	extends
		Omit<React.ButtonHTMLAttributes<HTMLButtonElement>, "size">,
		Omit<VariantProps<typeof circleButtonStyles>, "labeled"> {
	icon?: React.ElementType;
	/** @deprecated Use variant="active" or variant="accent" instead */
	active?: boolean;
	/** @deprecated Use variant="accent" instead */
	activeAccent?: boolean;
}

export const CircleButton = forwardRef<HTMLButtonElement, CircleButtonProps>(
	(
		{
			icon: Icon,
			active,
			activeAccent,
			variant,
			size,
			className,
			children,
			...props
		},
		ref,
	) => {
		// Resolve legacy active/activeAccent props to variant
		const resolvedVariant =
			variant ??
			(active && activeAccent ? "accent" : active ? "active" : "default");

		return (
			<button type="button"
				ref={ref}
				className={clsx(
					circleButtonStyles({
						variant: resolvedVariant,
						size,
						labeled: Boolean(children),
					}),
					children && "w-auto gap-2 px-3",
					className,
				)}
				// An icon-only button is named by its tooltip unless it has a label.
				aria-label={props["aria-label"] ?? (children ? undefined : props.title)}
				{...props}
			>
				{Icon && <Icon className="size-[18px]" weight="bold" />}
				{children && <span className="text-xs font-medium">{children}</span>}
			</button>
		);
	},
);

CircleButton.displayName = "CircleButton";
