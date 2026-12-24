import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { toHex, type Rgb } from "../../../../packages/interface/src/theme/color";
import { CONTRAST_RULES, measureContrast } from "../../../../packages/interface/src/theme/contrast";
import { readThemeCss } from "../../../../packages/interface/src/theme/css";
import { THEME_TOKENS } from "../../../../packages/interface/src/theme/tokens";
import { colors, withAlpha } from "./colors";

const app = join(import.meta.dir, "../..");
const read = (path: string) => readFileSync(join(app, path), "utf8");
const css = (name: string) => read(`../../packages/wingdrive-tokens/src/css/themes/${name}.css`);

type Palette = { [name: string]: string | Palette };

/** `{ app: { DEFAULT, darkBox } }` as `{ "app": …, "app-dark-box": … }`, the names of the desktop tokens. */
const flatten = (palette: Palette, prefix = ""): Record<string, string> =>
	Object.fromEntries(
		Object.entries(palette).flatMap(([key, value]) => {
			const name = key === "DEFAULT" ? prefix : `${prefix && `${prefix}-`}${key.replace(/[A-Z]/g, "-$&").toLowerCase()}`;
			return typeof value === "string" ? [[name, value]] : Object.entries(flatten(value, name));
		})
	);

const { black, white, ...phone } = flatten(colors);
const dark = readThemeCss(css("dark"), css("defaults")).base;

describe("the phone palette", () => {
	test("is WingDrive Dark of the desktop, with every token", () => {
		expect(phone).toEqual(dark as Record<string, string>);
		expect(Object.keys(phone).sort()).toEqual([...THEME_TOKENS].sort());
		expect([black, white]).toEqual(["#000000", "#ffffff"]);
	});

	test("reaches Tailwind under the names of the desktop classes", async () => {
		const { default: config } = await import("../../tailwind.config.js");
		expect(flatten(config.theme.extend.colors)).toEqual({ ...phone, black, white });
		expect(config.theme.extend.colors.app["dark-box"]).toBe(colors.app.darkBox);
	});

	test("can be read, with the limits of the desktop", () => {
		const measured = measureContrast(phone);
		expect(measured.length).toBe(CONTRAST_RULES.reduce((sum, rule) => sum + rule.on.length, 0));
		const unreadable = measured
			.filter((result) => !result.passes)
			.map(({ color, on, ratio, min }) => `${color} on ${on}: ${ratio.toFixed(2)}, needs ${min}`);
		expect(unreadable).toEqual([]);
	});

	test("adds an opacity in the format of React Native", () => {
		expect(withAlpha("#7c3aed", 0.2)).toBe("#7c3aed33");
		expect(withAlpha("#7c3aed", 0)).toBe("#7c3aed00");
		expect(withAlpha("#7c3aed", 1)).toBe("#7c3aedff");
	});
});

describe("before the first screen", () => {
	const background = colors.app.DEFAULT;

	test("the Expo config uses the brand background", () => {
		const { expo } = JSON.parse(read("app.json"));
		const splash = expo.plugins.find((plugin: unknown) => Array.isArray(plugin) && plugin[0] === "expo-splash-screen");
		expect(splash[1].backgroundColor.toLowerCase()).toBe(background);
		expect(expo.android.adaptiveIcon.backgroundColor.toLowerCase()).toBe(background);
		expect(expo.userInterfaceStyle).toBe("dark");
	});

	test("Android uses the brand background for the splash, the window and the icon", () => {
		const values = "android/app/src/main/res/values";
		const native = Object.fromEntries(
			[...read(`${values}/colors.xml`).matchAll(/name="(\w+)">(#\w+)</g)].map((match) => [match[1], match[2].toLowerCase()])
		);
		expect(native).toEqual({
			splashscreen_background: background,
			iconBackground: background,
			colorPrimary: colors.accent.DEFAULT,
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
