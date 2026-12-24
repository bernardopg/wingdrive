import { act, useState } from "react";
import { beforeEach, describe, expect, test } from "bun:test";
import type { CustomTheme } from "@wingdrive/ts-client";
import { writeThemeFile } from "../../../../../packages/interface/src/theme/themeFile";
import { alert, phone, router, screen, setColorScheme } from "../../__fixtures__/screenTest";
import { mutate, queries, registerScreenTest } from "../../__fixtures__/screenClient";
import { diskFiles, fileTexts, pickNext } from "../../__fixtures__/fileSystem";

registerScreenTest();

const { AppearanceScreen } = await import("./AppearanceScreen");
const { AppTheme, CoreTheme, useColors, useScheme } = await import("../../theme/AppTheme");
const { useThemeStore } = await import("../../theme/themeStore");

const mine: CustomTheme = { id: "mine", name: "Mine", base: "light", colors: { app: "#fff7e0" } };
const PICKED = "file:///cache/DocumentPicker/0-random";

const setCore = (theme: string, custom_themes: CustomTheme[] = [mine]) =>
	queries.set("config.app.get", { data: { preferences: { theme, custom_themes } } });

async function show(theme = "dark") {
	setCore(theme);
	await screen.render(<AppearanceScreen />);
}

const radio = (label: string) => document.querySelector<HTMLElement>(`[aria-checked][aria-label="${label}"]`)!;
const checked = () =>
	[...document.querySelectorAll('[aria-checked="true"]')].map((node) => node.getAttribute("aria-label"));

beforeEach(() => {
	phone.scheme = "dark";
	useThemeStore.setState(useThemeStore.getInitialState(), true);
});

describe("Appearance screen", () => {
	test("chooses a brand theme, the system default or a custom theme", async () => {
		await show();
		expect(checked()).toEqual(["WingDrive Dark"]);
		for (const [label, theme] of [["WingDrive Light", "light"], ["System default", "system"], ["Mine", "custom:mine"]]) {
			await act(async () => radio(label).click());
			expect(mutate).toHaveBeenLastCalledWith("config.app.update", { theme }, expect.any(Object));
		}
		await show("custom:mine");
		expect(checked()).toEqual(["Mine"]);
	});

	test("shows WingDrive Dark for a theme that only a computer draws", async () => {
		await show("midnight");
		expect(checked()).toEqual(["WingDrive Dark"]);
	});

	test("imports a theme file, uses it and removes the copy", async () => {
		await show();
		pickNext("warm.wingtheme.json");
		fileTexts.set(PICKED, writeThemeFile({ name: "Warm", base: "light", colors: { app: "#fff7e0" } }));
		await screen.press("Import a theme file");
		expect(mutate).toHaveBeenLastCalledWith(
			"config.themes.save",
			{ name: "Warm", base: "light", colors: { app: "#fff7e0" }, activate: true },
			expect.any(Object),
		);
		expect(diskFiles.has(PICKED)).toBe(false);
	});

	test("says why a file is not a theme, and saves nothing", async () => {
		await show();
		pickNext("notes.json");
		fileTexts.set(PICKED, "{}");
		await screen.press("Import a theme file");
		expect(alert).toHaveBeenLastCalledWith("Could not import the theme", "This file is not a WingDrive theme.");
		expect(mutate).not.toHaveBeenCalled();
	});

	test("asks before it deletes a theme", async () => {
		await show();
		await screen.press("Delete Mine");
		expect(mutate).not.toHaveBeenCalled();
		await screen.confirmAlert("Delete");
		expect(mutate).toHaveBeenLastCalledWith("config.themes.delete", { id: "mine" }, expect.any(Object));
	});

	test("goes back", async () => {
		await show();
		await screen.press("Go back");
		expect(router.back).toHaveBeenCalledTimes(1);
	});
});

describe("the theme of the app", () => {
	let mounts = 0;
	function Probe() {
		// A new number would mean that the screen was mounted again.
		const [mount] = useState(() => ++mounts);
		return <output data-id={mount} data-scheme={useScheme()} style={{ color: useColors().ink.DEFAULT }} />;
	}
	const app = (
		<AppTheme>
			<CoreTheme />
			<Probe />
		</AppTheme>
	);
	const drawn = () => ({
		background: document.querySelector<HTMLElement>("[data-app]")!.dataset.app,
		navigation: document.querySelector<HTMLElement>("[data-navigation]")!.dataset.navigation,
		bar: document.querySelector<HTMLElement>("[data-status-bar]")!.dataset.statusBar,
		scheme: document.querySelector<HTMLElement>("[data-scheme]")!.dataset.scheme,
		mount: document.querySelector<HTMLElement>("[data-id]")!.dataset.id,
	});

	test("changes on a mounted screen when the core reports another theme", async () => {
		setCore("dark");
		await screen.render(app);
		const before = drawn();
		expect(before).toMatchObject({ background: "#0f0a1f", navigation: "#0f0a1f", bar: "light", scheme: "dark" });
		expect(setColorScheme).toHaveBeenLastCalledWith("dark");

		setCore("custom:mine");
		await screen.render(<AppTheme><CoreTheme /><Probe /></AppTheme>);
		expect(drawn()).toEqual({ background: "#fff7e0", navigation: "#fff7e0", bar: "dark", scheme: "light", mount: before.mount });
		expect(setColorScheme).toHaveBeenLastCalledWith("light");
	});

	test("starts in the last theme, before the core answers", async () => {
		useThemeStore.setState({ theme: "custom:mine", customThemes: [mine], adopted: true });
		queries.delete("config.app.get");
		await screen.render(app);
		expect(drawn().background).toBe("#fff7e0");
	});

	test("stays dark after an update from a version where phones ignored the theme", async () => {
		setCore("system");
		phone.scheme = "light";
		await screen.render(app);
		expect(drawn()).toMatchObject({ background: "#0f0a1f", scheme: "dark" });
		expect(mutate).toHaveBeenCalledTimes(1);
		expect(mutate.mock.lastCall?.slice(0, 2)).toEqual(["config.app.update", { theme: "dark" }]);
	});

	test("follows the phone with the system default", async () => {
		useThemeStore.setState({ adopted: true });
		setCore("system");
		phone.scheme = "light";
		await screen.render(app);
		expect(drawn().scheme).toBe("light");
		expect(setColorScheme).toHaveBeenLastCalledWith("unspecified");
		expect(mutate).not.toHaveBeenCalled();
	});
});
