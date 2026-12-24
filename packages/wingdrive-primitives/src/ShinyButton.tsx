"use client";

import { ArrowCircleDown, type Icon } from "@phosphor-icons/react";
import { cva, type VariantProps } from "class-variance-authority";
import clsx from "clsx";
import { type ComponentProps, isValidElement, type ReactNode, useId } from "react";

const shinyButtonVariants = cva(
	[
		"focus-visible:ring-2 focus-visible:ring-accent noise with-rounded-2px-border-images inline-flex flex-row items-center justify-center gap-x-2 overflow-hidden",
		"bg-accent [--border-image:linear-gradient(to_bottom,var(--color-accent-faint),transparent_75%)]",
		"will-change-transform will-change-[box-shadow]",
		"transition-[box-shadow,filter,transform] duration-200 ease-out",
		"cursor-pointer",
	],
	{
		variants: {
			size: {
				default: "rounded-xl py-2 pe-4 ps-3",
				small: "rounded-xl px-3 py-1.5 text-sm",
			},
			glow: {
				lg: "shadow-[0_0px_2.5rem_color-mix(in_srgb,var(--color-accent)_50%,transparent)] hover:shadow-[0_0px_3.5rem_color-mix(in_srgb,var(--color-accent)_70%,transparent)] hover:brightness-105",
				sm: "shadow-[0_0.125rem_1.25rem_color-mix(in_srgb,var(--color-accent)_50%,transparent)] hover:shadow-[0_0.25rem_2rem_color-mix(in_srgb,var(--color-accent)_70%,transparent)] hover:brightness-105",
				none: "",
			},
		},
		defaultVariants: {
			size: "default",
			glow: "lg",
		},
	},
);

type BaseShinyButtonProps = VariantProps<typeof shinyButtonVariants> & {
	icon?: Icon | ReactNode;
	children: ReactNode;
	className?: string;
};

type ShinyButtonAsButton = BaseShinyButtonProps &
	Omit<ComponentProps<"button">, "size"> & {
		href?: never;
	};

type ShinyButtonAsLink = BaseShinyButtonProps &
	Omit<ComponentProps<"a">, "size"> & {
		href: string;
	};

export type ShinyButtonProps = ShinyButtonAsButton | ShinyButtonAsLink;

export function ShinyButton({
	icon: IconComponent = <ArrowCircleDown weight="bold" size={22} />,
	size,
	glow,
	children,
	className,
	href,
	...props
}: ShinyButtonProps) {
	const id = useId();
	// Phosphor icons are forwardRef objects, not functions, so an element check
	// tells a component apart from a ready node.
	const isIconComponent =
		typeof IconComponent === "function" ||
		(typeof IconComponent === "object" &&
			IconComponent !== null &&
			"$$typeof" in IconComponent &&
			!isValidElement(IconComponent));
	const iconSize = size === "small" ? 18 : 22;
	const IconAsComponent = IconComponent as Icon;

	const content = (
		<>
			{isIconComponent ? (
				<IconAsComponent
					weight="bold"
					size={iconSize}
					fill={`url(#${id}-cta-gradient)`}
				>
					<linearGradient
						id={`${id}-cta-gradient`}
						x1="0%"
						y1="0%"
						x2="0%"
						y2="100%"
					>
						<stop
							stopColor="var(--color-accent-ink)"
							offset="0%"
						/>
						<stop
							stopColor="var(--color-accent-ink)"
							stopOpacity={0.7}
							offset="100%"
						/>
					</linearGradient>
				</IconAsComponent>
			) : (
				IconComponent
			)}
			<span
				className={clsx(
					"text-center font-sans font-semibold leading-normal text-accent-ink will-change-transform",
					size === "small" ? "text-sm" : "text-base",
				)}
			>
				{children}
			</span>
		</>
	);

	const classes = clsx(shinyButtonVariants({ size, glow }), className);

	if (href) {
		return (
			<a
				{...(props as ComponentProps<"a">)}
				href={href}
				className={classes}
			>
				{content}
			</a>
		);
	}

	return (
		<button type="button"
			{...(props as ComponentProps<"button">)}
			className={classes}
		>
			{content}
		</button>
	);
}
