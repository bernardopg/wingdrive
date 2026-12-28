import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { CONTRAST_RULES, measureContrast } from "./contrast";
import { readThemeCss } from "./css";
import { isDarkColor } from "./derive";
import { ADAPTIVE_THEMES, BUILT_IN_THEMES, DEFAULT_THEME, THEME_CLASSES } from "./themes";
import { THEME_TOKENS } from "./tokens";

const root = join(import.meta.dir, "../../../..");
const read = (path: string) => readFileSync(join(root, path), "utf8");
const css = (name: string) => read(`packages/wingdrive-tokens/src/css/themes/${name}.css`);
const defaults = css("defaults");
const drawn = BUILT_IN_THEMES.filter((id) => id !== "system");

/** The strings of a list in a Rust file. */
const rustList = (source: string, name: string) => {
	const list = new RegExp(`${name}: &\\[&str\\] = &\\[([^\\]]*)\\]`).exec(source)?.[1] ?? "";
	return [...list.matchAll(/"([^"]+)"/g)].map((match) => match[1]);
};

describe("built-in themes", () => {
	for (const id of drawn) {
		for (const [variant, colors] of Object.entries(readThemeCss(css(id), defaults))) {
			test(`${id} (${variant}) sets every color and can be read`, () => {
				expect(THEME_TOKENS.filter((token) => !colors?.[token])).toEqual([]);
				const measured = measureContrast(colors!);
				expect(measured.length).toBe(CONTRAST_RULES.reduce((sum, rule) => sum + rule.on.length, 0));
				const unreadable = measured
					.filter((result) => !result.passes)
					.map(({ color, on, ratio, min }) => `${color} on ${on}: ${ratio.toFixed(2)}, needs ${min}`);
				expect(unreadable).toEqual([]);
			});
		}
	}

	test("scrollbars and native controls get the light or dark look of each background", () => {
		for (const id of drawn) {
			const declared = [...css(id).matchAll(/^\t+color-scheme: (\w+);$/gm)].map((match) => match[1]);
			const drawnAs = Object.values(readThemeCss(css(id), defaults)).map((colors) => (isDarkColor(colors!.app!) ? "dark" : "light"));
			expect([id, declared]).toEqual([id, drawnAs]);
		}
	});

	test("each file is a theme that the interface offers and both apps import", () => {
		const files = readdirSync(join(root, "packages/wingdrive-tokens/src/css/themes"))
			.map((name) => name.replace(".css", ""))
			.filter((name) => name !== "defaults");
		expect(files.sort()).toEqual([...drawn].sort());
		const sheets = [read("apps/tauri/src/index.css"), read("apps/web/src/index.css")];
		for (const id of drawn) {
			expect(css(id)).toContain(`.${THEME_CLASSES[id] || "dark-theme"} {`);
			// base.css imports the default theme
			if (id !== DEFAULT_THEME) for (const sheet of sheets) expect(sheet).toContain(`themes/${id}"`);
			expect(css(id).includes("prefers-color-scheme")).toBe(ADAPTIVE_THEMES.has(id));
		}
	});

	test("Tailwind starts from the colors of the default theme", () => {
		const theme = read("packages/wingdrive-tokens/src/css/theme.css");
		expect(readThemeCss(theme, "").base).toEqual(readThemeCss(css(DEFAULT_THEME), "").base);
	});
});

describe("the core and the desktop shell", () => {
	const core = read("core/src/config/theme.rs");

	test("accept the same themes and colors as the interface", () => {
		expect(rustList(core, "BUILT_IN_THEMES").sort()).toEqual([...BUILT_IN_THEMES].sort());
		expect(rustList(core, "THEME_TOKENS").sort()).toEqual([...THEME_TOKENS].sort());
		expect(core).toContain(`DEFAULT_THEME: &str = "${DEFAULT_THEME}"`);
	});

	test("share the same themes through a synced folder", () => {
		const shell = read("apps/tauri/src-tauri/src/appearance.rs");
		const accepted = /value\.theme\.as_str\(\),([\s\S]*?)\) \{/.exec(shell)?.[1] ?? "";
		expect([...accepted.matchAll(/"([^"]+)"/g)].map((match) => match[1]).sort()).toEqual([...BUILT_IN_THEMES].sort());
	});
});
