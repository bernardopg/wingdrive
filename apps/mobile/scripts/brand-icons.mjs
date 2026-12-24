#!/usr/bin/env bun
/**
 * Writes the icons of the phone app in the colors of WingDrive Dark.
 *
 * The desktop app recolors each drawing when it shows it, because its theme can change. The phone has one
 * theme and no canvas, so it ships the drawings already recolored, with the same code. `metro.config.js`
 * serves a file of `assets/icons` in place of the one with the same name in `packages/assets/icons`.
 *
 * Run it with `bun apps/mobile/scripts/brand-icons.mjs` after a change to the icons or to their colors.
 * It uses sharp from the website: `cd website && bun install` first.
 */
import { mkdirSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { basename, join } from "node:path";
import { parseColor } from "../../../packages/interface/src/theme/color";
import { readThemeCss } from "../../../packages/interface/src/theme/css";
import { iconTokenOf, recolorPixels } from "../../../packages/interface/src/theme/iconTint";

const root = join(import.meta.dir, "../../..");
const sharp = createRequire(join(root, "website/package.json"))("sharp");
const from = join(root, "packages/assets/icons");
const into = join(root, "apps/mobile/assets/icons");
const theme = (name) => readFileSync(join(root, "packages/wingdrive-tokens/src/css/themes", `${name}.css`), "utf8");
const colors = readThemeCss(theme("dark"), theme("defaults")).base;

/** The largest drawing on a phone is 128 points wide, at three pixels for each point. */
const LARGEST = 384;

rmSync(into, { recursive: true, force: true });
mkdirSync(into, { recursive: true });
// The light drawings are for a light window, which the phone app does not have.
const names = readdirSync(from).filter((file) => file.endsWith(".webp") && !file.endsWith("_Light.webp") && iconTokenOf(basename(file, ".webp")));

async function brand(file) {
	const token = iconTokenOf(basename(file, ".webp"));
	const accent = token === "icon-file" ? parseColor(colors["icon-folder"]) : null;
	const image = sharp(join(from, file)).resize({ width: LARGEST, height: LARGEST, fit: "inside", withoutEnlargement: true });
	const { data, info } = await image.ensureAlpha().raw().toBuffer({ resolveWithObject: true });
	recolorPixels(new Uint8ClampedArray(data.buffer, data.byteOffset, data.length), token, parseColor(colors[token]), accent);
	await sharp(data, { raw: { width: info.width, height: info.height, channels: 4 } }).webp({ quality: 88 }).toFile(join(into, file));
}

await Promise.all(names.map(brand));
console.log(`${names.length} icons in ${into}`);
