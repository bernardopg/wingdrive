import { describe, expect, test } from "bun:test";
import { contrastRatio, hslToRgb, mix, parseColor, readableOn, rgbToHsl, toHex } from "./color";
import { fixContrast, measureContrast } from "./contrast";
import { deriveTheme, inkOn, isDarkColor, MAIN_COLORS } from "./derive";
import { readThemeFile, themeFileName, writeThemeFile } from "./themeFile";
import { iconTokenOf, recolorPixels } from "./iconTint";
import { THEME_TOKENS, type ThemeColors } from "./tokens";
import { readThemeCss } from "./css";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const theme = (name: string): ThemeColors =>
	readThemeCss(readFileSync(join(import.meta.dir, `../../../wingdrive-tokens/src/css/themes/${name}.css`), "utf8"), "").base;

describe("colors", () => {
	test("reads the forms that the theme files use and nothing else", () => {
		expect(parseColor("#7C3AED")).toEqual([124, 58, 237]);
		expect(parseColor("#fff")).toEqual([255, 255, 255]);
		expect(toHex(parseColor("hsl(208, 100%, 57%)")!)).toBe("#2499ff");
		expect(toHex(parseColor("rgb(10 20 30)")!)).toBe("#0a141e");
		for (const bad of ["", "red", "#12345", "original", "rgb(a, b, c)", "url(x)"]) expect(parseColor(bad)).toBeNull();
	});

	test("converts to HSL and back", () => {
		for (const hex of ["#7c3aed", "#34d399", "#0f0a1f", "#ffffff", "#808080", "#fbbf24"]) {
			expect(toHex(hslToRgb(rgbToHsl(parseColor(hex)!)))).toBe(hex);
		}
	});

	test("measures contrast as WCAG does", () => {
		expect(contrastRatio("#000000", "#ffffff")).toBeCloseTo(21, 5);
		expect(contrastRatio("#777777", "#ffffff")).toBeCloseTo(4.48, 2);
		expect(contrastRatio("#777777", "original")).toBeNull();
		expect(mix("#000000", "#ffffff", 0.5)).toBe("#808080");
		expect(mix("original", "#ffffff", 0.5)).toBe("original");
	});

	test("moves a color only as far as needed", () => {
		const limits = [{ background: "#0f0a1f", min: 4.5 }];
		expect(readableOn("#ffffff", limits)).toBe("#ffffff");
		const fixed = readableOn("#4c3d8f", limits)!;
		expect(contrastRatio(fixed, "#0f0a1f")).toBeGreaterThanOrEqual(4.5);
		expect(contrastRatio(fixed, "#0f0a1f")).toBeLessThan(4.7);
		// No color reads on black and on white at 7
		expect(readableOn("#808080", [{ background: "#000000", min: 7 }, { background: "#ffffff", min: 7 }])).toBeNull();
		expect(readableOn("original", limits)).toBeNull();
	});
});

describe("a theme from its main colors", () => {
	const cases = [
		["dark", "app", "#2b1a10"],
		["dark", "app", "#ffffff"],
		["light", "app", "#101820"],
		["light", "sidebar", "#203040"],
		["dark", "ink", "#ffe0b0"],
		["dark", "accent", "#ffd000"],
		["light", "accent", "#ffd000"],
		["dark", "symbol", "#ff8800"],
	] as const;
	for (const [base, main, value] of cases) {
		test(`${main} ${value} over ${base} stays complete and readable`, () => {
			// A person who changes the background usually changes the text next
			const next = deriveTheme(theme(base), main, value);
			expect(next[main]).toBe(value);
			expect(THEME_TOKENS.filter((token) => !next[token])).toEqual([]);
			const unreadable = measureContrast(next).filter((result) => !result.passes && result.color !== main);
			expect(unreadable.map(({ color, on, ratio }) => `${color}/${on} ${ratio.toFixed(2)}`)).toEqual([]);
		});
	}

	test("an icon color changes only its icons", () => {
		const before = theme("dark");
		expect(deriveTheme(before, "icon-folder", "#ff0000")).toEqual({ ...before, "icon-folder": "#ff0000" });
	});

	test("text on a filled button is white when white can be read", () => {
		expect(inkOn("#7c3aed")).toBe("#ffffff");
		expect(inkOn("#ffd000")).toBe("#0b0b10");
		expect(isDarkColor("#0f0a1f")).toBe(true);
		expect(isDarkColor("#ffffff")).toBe(false);
		expect(MAIN_COLORS.every((token) => THEME_TOKENS.includes(token))).toBe(true);
	});

	test("one action fixes a color on all its backgrounds", () => {
		const broken = { ...theme("light"), "ink-faint": "#cccccc" };
		expect(measureContrast(broken).some((result) => !result.passes)).toBe(true);
		const fixed = { ...broken, "ink-faint": fixContrast(broken, "ink-faint")! };
		expect(measureContrast(fixed).every((result) => result.passes)).toBe(true);
	});
});

describe("theme files", () => {
	const colors = { accent: "#ff8800", "icon-file": "original" };

	test("an exported theme reads back the same", () => {
		const draft = { name: "Pôr do sol", base: "light" as const, colors };
		expect(readThemeFile(writeThemeFile(draft))).toEqual({ theme: draft });
		expect(themeFileName("Pôr do sol!")).toBe("po-r-do-sol.wingtheme.json");
		expect(themeFileName("日本")).toBe("theme.wingtheme.json");
	});

	test("a file that is not a safe theme is refused with the reason", () => {
		const file = (patch: object) => JSON.stringify({ format: "wingdrive-theme", version: 1, name: "A", base: "dark", colors: {}, ...patch });
		const cases: [string, string][] = [
			["{", "format"],
			["[]", "format"],
			["null", "format"],
			[file({ format: "other" }), "format"],
			[file({ base: "nord" }), "format"],
			[file({ colors: [] }), "format"],
			[file({ version: 2 }), "version"],
			[file({ name: " " }), "name"],
			[file({ name: "a\nb" }), "name"],
			[file({ name: "x".repeat(61) }), "name"],
			[file({ colors: { nope: "#000000" } }), "color"],
			[file({ colors: { accent: "url(https://example.com/x)" } }), "color"],
			[file({ colors: { accent: "original" } }), "color"],
			[file({ colors: { accent: 7 } }), "color"],
			[file({ name: "x".repeat(20_000) }), "size"],
		];
		for (const [text, error] of cases) expect(readThemeFile(text)).toEqual({ error } as never);
	});
});

describe("icon colors", () => {
	test("logos keep their colors and the rest has a token", () => {
		expect(iconTokenOf("Folder_Light")).toBe("icon-folder");
		expect(iconTokenOf("Drive")).toBe("icon-device");
		expect(iconTokenOf("Document_pdf")).toBe("icon-file");
		for (const logo of ["Drive-GoogleDrive", "Dropbox", "ApplePhotos", "Heart", ""]) expect(iconTokenOf(logo)).toBeNull();
	});

	const pixels = () =>
		new Uint8ClampedArray([
			...[36, 153, 255, 255], // blue
			...[20, 120, 230, 255], // darker blue
			...[36, 38, 46, 255], // page
			...[46, 48, 56, 255], // lighter page
			...[255, 255, 255, 255], // white symbol
			...[36, 153, 255, 0], // transparent
		]);
	const at = (data: Uint8ClampedArray, index: number) => [...data.slice(index * 4, index * 4 + 4)];

	test("a folder changes its blue and keeps the shading", () => {
		const data = pixels();
		recolorPixels(data, "icon-folder", [124, 58, 237]);
		const [light, dark] = [0, 1].map((index) => rgbToHsl(at(data, index).slice(0, 3) as [number, number, number]));
		expect(Math.round(light[0])).toBeCloseTo(262, -1);
		expect(light[2]).toBeGreaterThan(dark[2]);
		for (const index of [2, 3, 4, 5]) expect(at(data, index)).toEqual(at(pixels(), index));
	});

	test("a file changes its page and keeps the symbols on it", () => {
		const data = pixels();
		recolorPixels(data, "icon-file", [80, 60, 140]);
		expect(at(data, 2)).not.toEqual(at(pixels(), 2));
		for (const index of [0, 1, 4, 5]) expect(at(data, index)).toEqual(at(pixels(), index));
	});

	test("the blue parts of a file take the color of the folders, and the other colors stay", () => {
		const data = pixels();
		recolorPixels(data, "icon-file", [80, 60, 140], [124, 58, 237]);
		expect(Math.round(rgbToHsl(at(data, 0).slice(0, 3) as [number, number, number])[0])).toBeCloseTo(262, -1);
		for (const index of [4, 5]) expect(at(data, index)).toEqual(at(pixels(), index));
	});

	test("an image without pixels to change stays", () => {
		const empty = new Uint8ClampedArray(16);
		recolorPixels(empty, "icon-folder", [1, 2, 3]);
		expect([...empty]).toEqual(new Array(16).fill(0));
	});
});
