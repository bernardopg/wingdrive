/** A `#rrggbb` color with an opacity from 0 to 1, as `#rrggbbaa`. The colors come from `useColors()`. */
export function withAlpha(color: string, opacity: number): string {
	return `${color}${Math.round(opacity * 255).toString(16).padStart(2, "0")}`;
}
