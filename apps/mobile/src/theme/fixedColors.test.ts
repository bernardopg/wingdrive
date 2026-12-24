import { expect, test } from "bun:test";
import { Glob } from "bun";
import { join } from "node:path";
import colors from "@wingdrive/tokens/raw-colors";

const src = join(import.meta.dir, "..");
const UTILITY = "(?:bg|text|border(?:-[trblxyse])?|ring|fill|stroke|from|via|to|divide|outline|decoration|caret|accent|placeholder|shadow)";
const PALETTE =
	"white|black|gray|zinc|neutral|stone|slate|red|orange|amber|yellow|lime|green|emerald|teal|cyan|sky|blue|indigo|violet|purple|fuchsia|pink|rose";
const FIXED = new RegExp(
	[
		// bg-red-500, text-white
		`\\b${UTILITY}-(?:${PALETTE})(?:-\\d{2,3})?\\b`,
		// bg-[#123456]
		`\\b${UTILITY}-\\[(?:#|rgb|hsl)`,
		// "#fff", "#ff5555"
		"[\"'`]#(?:[0-9a-fA-F]{3,4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})\\b",
		"[\"'`](?:rgb|hsl)a?\\(",
		// color="white", thumbColor: "white"
		`[cC]olor\\w*\\s*[=:]\\s*\\{?\\s*["'\`](?:${PALETTE})["'\`]`,
		// The palette has both for the desktop. Use accent.ink, ink or app.shade.
		"\\bcolors\\.(?:white|black)\\b",
	].join("|"),
	"g"
);

const SCRIM = "darkens what is behind a dialog, in every theme";
const CAMERA = "a scrim, controls over the camera image, and white behind a QR code so that a camera can read it";
const WING = "the colors offered for a new wing";

/**
 * Files that may hold a color that is not a theme token, why, and how many. The list only gets shorter: use a token
 * (`docs/react/ui/colors.mdx`) in new code, as a class or from `useColors()`.
 */
const ALLOWED: Record<string, [reason: string, count: number]> = {
	"components/ActionsSheet.tsx": [SCRIM, 1],
	"components/GlassContextMenu.tsx": [SCRIM, 1],
	"components/LibrarySwitcherPanel.tsx": [SCRIM, 1],
	"components/PairingPanel.tsx": [CAMERA, 5],
	"components/RenameDialog.tsx": [SCRIM, 1],
	"components/wingdrop/WingdropOfferSheet.tsx": [SCRIM, 1],
	"screens/browse/BrowseScreen.tsx": [WING, 6],
	"screens/overview/components/DevicePanel.tsx": [SCRIM, 1],
};

const sources: Record<string, string> = {};
for await (const found of new Glob("**/*.{ts,tsx}").scan(src)) {
	const path = found.replaceAll("\\", "/");
	if (!/\.test\.tsx?$|__fixtures__|__tests__/.test(path)) sources[path] = await Bun.file(join(src, path)).text();
}

test("a screen takes its colors from the theme", () => {
	const found = Object.fromEntries(
		Object.entries(sources).flatMap(([path, text]) => {
			const count = (text.match(FIXED) ?? []).length;
			return count ? [[path, count]] : [];
		})
	);
	expect(found).toEqual(Object.fromEntries(Object.entries(ALLOWED).map(([path, [, count]]) => [path, count])));
});

test("the check sees each way to write a fixed color", () => {
	const fixed = [
		'className="text-red-500"', 'className="bg-black/50"', 'className="border-t-blue-400"', 'className="bg-[#123456]"',
		'color="#fff"', 'color="hsl(1, 2%, 3%)"', "color: 'rgba(0, 0, 0, 0.5)'", 'color="white"', "color={colors.white}",
	];
	expect(fixed.filter((code) => !code.match(FIXED))).toEqual([]);
	const themed = ['className="text-ink"', 'variant="gray"', "color={colors.accent.ink}", 'className="bg-accent/10"', '"#general"'];
	expect(themed.filter((code) => code.match(FIXED))).toEqual([]);
});

test("a color class names a token that exists", () => {
	const kebab = (name: string) => name.replace(/[A-Z]/g, "-$&").toLowerCase();
	const known = new Set(
		Object.entries(colors).flatMap(([group, value]) =>
			typeof value === "string"
				? [group]
				: Object.keys(value).map((key) => (key === "DEFAULT" ? group : `${group}-${kebab(key)}`))
		)
	);
	const token = new RegExp(`\\b${UTILITY}-((?:accent|link|ink|symbol|icon|app|sidebar|menu|status)(?:-[a-zA-Z]+)*)`, "g");
	const unknown = Object.entries(sources).flatMap(([path, text]) =>
		[...text.matchAll(token)].filter((match) => !known.has(match[1])).map((match) => `${path}: ${match[0]}`)
	);
	// Tailwind draws nothing for an unknown name, and says nothing.
	expect(unknown).toEqual([]);
});

test("text on the accent uses accent-ink, and accent is not a text color", () => {
	const misused = Object.entries(sources).filter(([, text]) => /\btext-accent(?!-ink)\b/.test(text)).map(([path]) => path);
	expect(misused).toEqual([]);
});
