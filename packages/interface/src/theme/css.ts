import { cssVariable, THEME_TOKENS, type ThemeColors } from "./tokens";

const COMMENT = /\/\*[\s\S]*?\*\//g;
const DARK_MEDIA = /@media \(prefers-color-scheme: dark\)\s*\{([\s\S]*?\})\s*\}/;

function declarations(css: string): Map<string, string> {
	return new Map(
		[...css.matchAll(/(--color-[a-z0-9-]+):\s*([^;]+);/g)].map((match) => [match[1], match[2].trim()])
	);
}

function resolve(values: Map<string, string>): ThemeColors {
	const read = (name: string, depth = 0): string | undefined => {
		const value = values.get(name);
		const reference = /^var\((--[a-z0-9-]+)\)$/.exec(value ?? "")?.[1];
		return reference && depth < 5 ? read(reference, depth + 1) : value;
	};
	return Object.fromEntries(
		THEME_TOKENS.flatMap((token) => {
			const value = read(cssVariable(token));
			return value ? [[token, value]] : [];
		})
	);
}

/**
 * Reads the colors of a theme file. An adaptive theme has a light variant and a dark one.
 * `defaults` holds the rules for tokens that the file leaves out.
 */
export function readThemeCss(css: string, defaults: string): { base: ThemeColors; dark?: ThemeColors } {
	const clean = css.replace(COMMENT, "");
	const dark = DARK_MEDIA.exec(clean);
	const base = new Map([...declarations(defaults.replace(COMMENT, "")), ...declarations(clean.replace(DARK_MEDIA, ""))]);
	return {
		base: resolve(base),
		...(dark && { dark: resolve(new Map([...base, ...declarations(dark[1])])) }),
	};
}
