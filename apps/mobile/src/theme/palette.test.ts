import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { toHex, type Rgb } from "../../../../packages/interface/src/theme/color";
import { CONTRAST_RULES, measureContrast } from "../../../../packages/interface/src/theme/contrast";
import { readThemeCss } from "../../../../packages/interface/src/theme/css";
import { THEME_TOKENS } from "../../../../packages/interface/src/theme/tokens";
import type { CustomTheme } from "@wingdrive/ts-client";
import dark from "@wingdrive/tokens/raw-colors";
import light from "@wingdrive/tokens/raw-colors-light";
import { withAlpha } from "./colors";
import { customPreference, flatten, paletteOf } from "./palette";

const app = join(import.meta.dir, "../..");
const read = (path: string) => readFileSync(join(app, path), "utf8");
const css = (name: string) => read(`../../packages/wingdrive-tokens/src/css/themes/${name}.css`);

const THEMES = { dark, light };

describe.each(["dark", "light"] as const)("the %s phone palette", (name) => {
	const { black, white, ...phone } = flatten(THEMES[name]);

	test("is the brand theme of the desktop, with every token", () => {
		expect(phone).toEqual(readThemeCss(css(name), css("defaults")).base as Record<string, string>);
		expect(Object.keys(phone).sort()).toEqual([...THEME_TOKENS].sort());
		expect([black, white]).toEqual(["#000000", "#ffffff"]);
	});

	test("can be read, with the limits of the desktop", () => {
		const measured = measureContrast(phone);
		expect(measured.length).toBe(CONTRAST_RULES.reduce((sum, rule) => sum + rule.on.length, 0));
		const unreadable = measured
			.filter((result) => !result.passes)
			.map(({ color, on, ratio, min }) => `${color} on ${on}: ${ratio.toFixed(2)}, needs ${min}`);
		expect(unreadable).toEqual([]);
	});
});

describe("a phone theme", () => {
	const mine: CustomTheme = {
		id: "mine",
		name: "Mine",
		base: "light",
		colors: { app: "#101820", "app-dark-box": "#0b1118", "icon-file": "original" },
	};

	test("sets a variable for each class color of Tailwind", async () => {
		const { default: config } = await import("../../tailwind.config.js");
		const { black, white, ...classes } = flatten(config.theme.extend.colors);
		const { variables } = paletteOf("dark", [], "dark");
		expect([black, white]).toEqual(["#000000", "#ffffff"]);
		for (const [token, value] of Object.entries(classes)) expect(value).toBe(`var(--wing-${token})`);
		const { "--wing-black": _black, "--wing-white": _white, ...used } = variables;
		expect(Object.keys(used).sort()).toEqual(Object.keys(classes).map((token) => `--wing-${token}`).sort());
		expect(variables["--wing-app-dark-box"]).toBe(dark.app.darkBox);
	});

	test("follows the phone with the system default", () => {
		expect(paletteOf("system", [], "light").colors).toEqual(light);
		expect(paletteOf("system", [], "dark").colors).toEqual(dark);
	});

	test("puts the custom colors over the theme that they start from", () => {
		const palette = paletteOf(customPreference("mine"), [mine], "dark");
		expect(palette.colors.app.DEFAULT).toBe("#101820");
		expect(palette.variables["--wing-app-dark-box"]).toBe("#0b1118");
		expect(palette.colors.ink).toEqual(light.ink);
		// `original` keeps an image as it is. A symbol needs a color.
		expect(palette.colors.icon.file).toBe(light.icon.file);
		// The keyboard and the system bars follow the background, not the base.
		expect(palette.scheme).toBe("dark");
	});

	test("is WingDrive Dark when this phone does not have it", () => {
		expect(paletteOf(customPreference("gone"), [mine], "light")).toEqual(paletteOf("dark", [], "light"));
		expect(paletteOf("midnight", [], "light").colors).toEqual(dark);
	});

	test("adds an opacity in the format of React Native", () => {
		expect(withAlpha("#7c3aed", 0.2)).toBe("#7c3aed33");
		expect(withAlpha("#7c3aed", 0)).toBe("#7c3aed00");
		expect(withAlpha("#7c3aed", 1)).toBe("#7c3aedff");
	});
});

describe("before the first screen", () => {
	const background = dark.app.DEFAULT;

	test("the Expo config uses the brand background", () => {
		const { expo } = JSON.parse(read("app.json"));
		const splash = expo.plugins.find((plugin: unknown) => Array.isArray(plugin) && plugin[0] === "expo-splash-screen");
		expect(splash[1].backgroundColor.toLowerCase()).toBe(background);
		expect(expo.android.adaptiveIcon.backgroundColor.toLowerCase()).toBe(background);
		// "dark" would keep the keyboard, the alerts and the system bars dark in WingDrive Light.
		expect(expo.userInterfaceStyle).toBe("automatic");
		expect(read("ios/WingDrive/Info.plist")).toMatch(/<key>UIUserInterfaceStyle<\/key>\s*<string>Automatic</);
	});

	test("Android uses the brand background for the splash, the window and the icon", () => {
		const values = "android/app/src/main/res/values";
		const native = Object.fromEntries(
			[...read(`${values}/colors.xml`).matchAll(/name="(\w+)">(#\w+)</g)].map((match) => [match[1], match[2].toLowerCase()])
		);
		expect(native).toEqual({
			splashscreen_background: background,
			iconBackground: background,
			colorPrimary: dark.accent.DEFAULT,
		});
		const windows = [...read(`${values}/styles.xml`).matchAll(/"android:windowBackground">([^<]+)</g)].map((match) => match[1]);
		expect(windows).toEqual(["@color/splashscreen_background", "@color/splashscreen_background"]);
	});

	test("iOS uses the brand background for the launch screen", () => {
		const storyboard = read("ios/WingDrive/SplashScreen.storyboard");
		const color = /key="backgroundColor" red="([\d.]+)" green="([\d.]+)" blue="([\d.]+)"/.exec(storyboard);
		expect(toHex(color!.slice(1).map((part) => Number(part) * 255) as Rgb)).toBe(background);
	});
});
