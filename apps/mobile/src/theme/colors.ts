/**
 * The theme colors for props that take a color and not a class: icons, spinners, placeholders, native views.
 * Use a class such as `text-ink-dull` everywhere else. docs/react/ui/colors.mdx says when to use each token.
 */
export { default as colors } from "@wingdrive/tokens/raw-colors";

/** A `#rrggbb` color with an opacity from 0 to 1, as `#rrggbbaa`. */
export function withAlpha(color: string, opacity: number): string {
	return `${color}${Math.round(opacity * 255).toString(16).padStart(2, "0")}`;
}
