import { afterEach, beforeAll, expect, test } from "bun:test";
import type { CustomTheme } from "@wingdrive/ts-client";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act, button, cleanup, click, fakeDaemon, fakePlatform, mount, type, waitFor, waitForText } from "../../__tests__/harness";
import type { Platform } from "../../contexts/PlatformContext";
import { readThemeFile } from "../../theme/themeFile";
import { THEME_TOKENS, type ThemeToken } from "../../theme/tokens";

const { AppearanceSettings } = await import("../pages/AppearanceSettings");
const { Toaster } = await import("@wingdrive/primitives");

const id = "5f0c9f6e-3a5f-4b0e-9d0b-0a4f4f2f7c11";
const mine: CustomTheme = { id, name: "Harbor", base: "dark", colors: { accent: "#0f766e" } };

beforeAll(() => {
  // The editor reads the colors of a built-in theme from its stylesheet
  const sheet = document.createElement("style");
  const css = (name: string) =>
    readFileSync(join(import.meta.dir, `../../../../wingdrive-tokens/src/css/themes/${name}.css`), "utf8");
  sheet.textContent = [css("defaults"), css("dark"), css("light")]
    .join("\n")
    .replaceAll("@layer base", "@media all")
    .replaceAll(":where(:root), .dark-theme", ".dark-theme");
  document.head.append(sheet);
});
afterEach(cleanup);

/** Answers like the core: what is saved is in the next answer. */
function open(themes: CustomTheme[] = [], theme = "dark", platform: Partial<Platform> = {}) {
  const preferences = { theme, language: "en", custom_themes: themes };
  const daemon = fakeDaemon({
    "query:config.app.get": () => ({ preferences: { ...preferences } }),
    "action:config.themes.save.input": (input: unknown) => {
      const saved = { ...(input as CustomTheme), id: (input as { id: string | null }).id ?? id };
      preferences.custom_themes = [...preferences.custom_themes.filter((item) => item.id !== saved.id), saved];
      preferences.theme = `custom:${saved.id}`;
      return saved;
    },
    "action:config.themes.delete.input": (input: unknown) => {
      preferences.custom_themes = preferences.custom_themes.filter((item) => item.id !== (input as { id: string }).id);
      preferences.theme = "dark";
      return null;
    },
  });
  return mount(<><AppearanceSettings /><Toaster /></>, { daemon, platform: fakePlatform(platform) }).then(() => daemon);
}
const field = (token: ThemeToken) => document.querySelector<HTMLInputElement>(`[data-token="${token}"] input:not([type])`)!;
const windowStyle = () => document.documentElement.getAttribute("style") ?? "";

test("a new theme is edited over a preview of every color and saved with what changed", async () => {
  const daemon = await open();
  await waitForText("New theme");
  await click(button("New theme"));
  await waitForText("Save and use");

  const shown = new Set(
    [...document.querySelectorAll("[data-tokens]")].flatMap((part) => part.getAttribute("data-tokens")!.split(" "))
  );
  expect(THEME_TOKENS.filter((token) => !shown.has(token))).toEqual([]);

  const before = windowStyle();
  await click(button("All colors"));
  expect(document.querySelectorAll("[data-token]").length).toBe(THEME_TOKENS.length);
  const accent = field("accent");
  const original = accent.value;
  await type(accent, "#0f766e");
  const preview = document.querySelector<HTMLElement>("[data-tokens]")!.closest<HTMLElement>('[style*="--color-accent"]')!;
  expect(preview.style.getPropertyValue("--color-accent")).toBe("#0f766e");
  // Only the preview changes until the person saves
  expect(windowStyle()).toBe(before);

  await click(button("Undo"));
  expect(field("accent").value).toBe(original);
  await click(button("Redo"));
  expect(field("accent").value).toBe("#0f766e");

  await type(field("accent"), "nonsense");
  expect(field("accent").getAttribute("aria-invalid")).toBe("true");

  await type(document.querySelector<HTMLInputElement>("form input[required]")!, "  Harbor ");
  await click(button("Save and use"));
  await waitFor(() => !document.querySelector("form input[required]"), "the editor to close");
  expect(daemon.callsTo("action:config.themes.save.input")).toEqual([
    { id: null, name: "Harbor", base: "dark", colors: { accent: "#0f766e" }, activate: true },
  ]);
  await waitForText("Harbor");
}, 20_000);

test("Cancel saves nothing and leaves the theme of the window", async () => {
  const daemon = await open([mine], `custom:${id}`);
  await waitForText("Harbor");
  const before = windowStyle();
  await click(button("Edit Harbor"));
  await type(field("accent"), "#ff0000");
  await click(button("Cancel"));
  await waitForText("Harbor");
  expect(windowStyle()).toBe(before);
  expect(daemon.callsTo("action:config.themes.save.input")).toEqual([]);
}, 20_000);

test("an unreadable color is reported and one click repairs it", async () => {
  await open();
  await waitForText("New theme");
  await click(button("New theme"));
  await waitForText("All text and symbols can be read");
  await click(button("All colors"));
  await type(field("ink"), "#1a1030");
  await waitForText("Fix all");
  await click(button("Fix all"));
  await waitForText("All text and symbols can be read");
  expect(field("ink").value).not.toBe("#1a1030");
}, 20_000);

test("a click on an element of the preview goes to its color", async () => {
  await open();
  await waitForText("New theme");
  await click(button("New theme"));
  const part = document.querySelector<HTMLElement>('[data-tokens^="status-error"]')!;
  await click(part);
  expect(document.querySelector('[data-token="status-error"]')?.className).toContain("border-accent");
}, 20_000);

test("a theme is copied, exported, imported and deleted", async () => {
  const files: [string, string][] = [];
  const daemon = await open([mine], `custom:${id}`, {
    saveTextFile: async (name: string, text: string) => {
      files.push([name, text]);
      return true;
    },
    confirm: (_message: string, answer: (yes: boolean) => void) => answer(true),
  });
  await waitForText("Harbor");
  await click(button("Export Harbor"));
  await waitForText("Exported Harbor");
  expect(files[0][0]).toEndWith(".json");
  expect(readThemeFile(files[0][1])).toEqual({ theme: { name: "Harbor", base: "dark", colors: { accent: "#0f766e" } } });

  await click(button("Duplicate Harbor"));
  await waitForText("Save and use");
  expect(document.querySelector<HTMLInputElement>("form input[required]")!.value).toContain("Harbor");
  expect(field("accent").value).toBe("#0f766e");
  await click(button("Cancel"));

  const picker = document.querySelector<HTMLInputElement>('input[type="file"]')!;
  const pick = (text: string) =>
    act(async () => {
      Object.defineProperty(picker, "files", { configurable: true, value: [new File([text], "theme.json")] });
      picker.dispatchEvent(new Event("change", { bubbles: true }));
    });
  await pick("not a theme");
  await waitFor(() => !!document.querySelector('[role="status"]')?.textContent, "the import error");
  expect(document.querySelector("form input[required]")).toBeNull();
  await pick(files[0][1].replace("#0f766e", "#1d4ed8"));
  await waitForText("Save and use");
  expect(field("accent").value).toBe("#1d4ed8");
  await click(button("Cancel"));

  await click(button("Delete Harbor"));
  await waitFor(() => !document.body.textContent!.includes("Harbor"), "the theme to go away");
  expect(daemon.callsTo("action:config.themes.delete.input")).toEqual([{ id }]);
}, 20_000);
