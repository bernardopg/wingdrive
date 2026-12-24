export type Rgb = [red: number, green: number, blue: number];
export type Hsl = [hue: number, saturation: number, lightness: number];

const clamp = (value: number, max: number) => Math.min(max, Math.max(0, value));

/** Reads `#rgb`, `#rrggbb`, `rgb()` and `hsl()`. Returns null for anything else, transparency included. */
export function parseColor(value: string): Rgb | null {
	const text = value.trim().toLowerCase();
	const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/.exec(text)?.[1];
	if (hex) {
		const full = hex.length === 3 ? [...hex].map((c) => c + c).join("") : hex;
		return [0, 2, 4].map((at) => Number.parseInt(full.slice(at, at + 2), 16)) as Rgb;
	}
	const call = /^(rgb|hsl)a?\(([^)]+)\)$/.exec(text);
	if (!call) return null;
	const parts = call[2].split(/[\s,/]+/).filter(Boolean).map((part) => Number.parseFloat(part));
	if (parts.length < 3 || parts.some(Number.isNaN)) return null;
	const [a, b, c] = parts;
	return call[1] === "rgb" ? [a, b, c] : hslToRgb([a, b, c]);
}

export const toHex = (rgb: Rgb) =>
	`#${rgb.map((part) => Math.round(clamp(part, 255)).toString(16).padStart(2, "0")).join("")}`;

export function hslToRgb([hue, saturation, lightness]: Hsl): Rgb {
	const s = clamp(saturation, 100) / 100;
	const l = clamp(lightness, 100) / 100;
	const span = s * Math.min(l, 1 - l);
	const part = (n: number) => {
		const k = (n + hue / 30 + 12) % 12;
		return 255 * (l - span * Math.max(-1, Math.min(k - 3, 9 - k, 1)));
	};
	return [part(0), part(8), part(4)];
}

export function rgbToHsl([red, green, blue]: Rgb): Hsl {
	const [r, g, b] = [red / 255, green / 255, blue / 255];
	const max = Math.max(r, g, b);
	const min = Math.min(r, g, b);
	const l = (max + min) / 2;
	const span = max - min;
	if (!span) return [0, 0, l * 100];
	const s = span / (1 - Math.abs(2 * l - 1));
	const h = max === r ? ((g - b) / span + 6) % 6 : max === g ? (b - r) / span + 2 : (r - g) / span + 4;
	return [h * 60, s * 100, l * 100];
}

/** `amount` of `over` on top of `under`, from 0 to 1. */
export function mix(under: string, over: string, amount: number): string {
	const a = parseColor(under);
	const b = parseColor(over);
	if (!a || !b) return under;
	return toHex(a.map((part, i) => part + (b[i] - part) * amount) as Rgb);
}

/** WCAG 2.2 relative luminance, from 0 to 1. */
export function luminance(rgb: Rgb): number {
	const [r, g, b] = rgb.map((part) => {
		const c = part / 255;
		return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
	});
	return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** WCAG 2.2 contrast ratio, from 1 to 21. Null when a color cannot be read. */
export function contrastRatio(one: string, other: string): number | null {
	const a = parseColor(one);
	const b = parseColor(other);
	if (!a || !b) return null;
	const [low, high] = [luminance(a), luminance(b)].sort((x, y) => x - y);
	return (high + 0.05) / (low + 0.05);
}

/** The color closest in lightness to `color` that reaches `limits` on each background, or null if none does. */
export function readableOn(color: string, limits: readonly { background: string; min: number }[]): string | null {
	const rgb = parseColor(color);
	if (!rgb) return null;
	const passes = (candidate: string) =>
		limits.every(({ background, min }) => (contrastRatio(candidate, background) ?? 0) >= min);
	const start = toHex(rgb);
	if (passes(start)) return start;
	const [hue, saturation, lightness] = rgbToHsl(rgb);
	for (let step = 0.5; step <= 100; step += 0.5) {
		for (const next of [lightness + step, lightness - step]) {
			if (next < 0 || next > 100) continue;
			const candidate = toHex(hslToRgb([hue, saturation, next]));
			if (passes(candidate)) return candidate;
		}
	}
	return null;
}
