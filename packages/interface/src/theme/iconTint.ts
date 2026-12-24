import { iconNameOf } from "@wingdrive/assets/util";
import { hslToRgb, parseColor, rgbToHsl, type Rgb } from "./color";
import type { IconToken } from "./tokens";

export type IconColors = Record<IconToken, string>;

const FOLDERS =
	/^(Folder|FolderNoSpace|FolderGrey|Folder-tag-xmp|Home|Location|LocationManaged|LocationReplica|NewLocation|MoveLocation|DeleteLocation|AppleFiles)$/;
const DEVICES =
	/^(Laptop|Mobile|Mobile-Android|Tablet|PC|Server|HDD|Drive|Drive-Darker|Devices|SD|Database|Storage|Node|Compute|Indexed)$/;
const FILES =
	/^(Document|Document_(doc|pdf|srt|xls|xmp|memory)|Text|TextAlt|Text_txt|Archive|Audio|Video|Image|Screenshot|ScreenshotAlt|Executable|Executable_old|Encrypted|Link|Alias|Config|Package|Application|Album|Collection|CollectionSparkle|Entity|Game|Terminal|Widget|Search|SearchAlt|Key|Keys|Lock|Globe|GlobeAlt|Mesh|TexturedMesh|Book|BookBlue|Code|Font|Dotfile|WebPageArchive|Unknown|Undefined)$/;

/** Which color an icon takes. Logos of other companies and art with its own meaning take none. */
export function iconTokenOf(name: string): IconToken | null {
	const base = name.replace(/_Light$/, "").replace(/-20$/, "");
	if (FOLDERS.test(base)) return "icon-folder";
	if (DEVICES.test(base)) return "icon-device";
	return FILES.test(base) ? "icon-file" : null;
}

const VIVID = 0.35;
const OPAQUE = 16;

/** Below this share of vivid pixels a device is a gray drawing with a colored light, such as a drive. */
const MOSTLY_VIVID = 0.3;

function chromaAt(pixels: Uint8ClampedArray, at: number) {
	const channels = [pixels[at], pixels[at + 1], pixels[at + 2]];
	return (Math.max(...channels) - Math.min(...channels)) / 255;
}

function isMostlyVivid(pixels: Uint8ClampedArray) {
	let opaque = 0;
	let vivid = 0;
	for (let at = 0; at < pixels.length; at += 4) {
		if (pixels[at + 3] < OPAQUE) continue;
		opaque += 1;
		if (chromaAt(pixels, at) >= VIVID) vivid += 1;
	}
	return vivid >= opaque * MOSTLY_VIVID;
}

type Picked = { at: number; hsl: [number, number, number] }[];

/** The blue of the drawings: a key, a globe or the lock on a page. Red, green and yellow have a meaning and stay. */
const isBlue = (hue: number) => hue >= 190 && hue <= 235;

/**
 * Recolors an icon in place and keeps its shading. Folders and colored devices change their vivid pixels, which
 * are the blue ones. Files and gray devices change the neutral pixels of the page or the case, so a badge, a
 * light or a symbol on it stays. The blue parts of a file take `accent`, the color of the folders.
 */
export function recolorPixels(pixels: Uint8ClampedArray, token: IconToken, color: Rgb, accent?: Rgb | null) {
	const wantsVivid = token === "icon-folder" || (token === "icon-device" && isMostlyVivid(pixels));
	const picked: Picked = [];
	const blue: Picked = [];
	for (let at = 0; at < pixels.length; at += 4) {
		if (pixels[at + 3] < OPAQUE) continue;
		const hsl = rgbToHsl([pixels[at], pixels[at + 1], pixels[at + 2]]);
		// Chroma, not HSL saturation, tells a gray page from a colored one: near black and near white are always "saturated".
		if (chromaAt(pixels, at) >= VIVID === wantsVivid) picked.push({ at, hsl });
		else if (token === "icon-file" && isBlue(hsl[0])) blue.push({ at, hsl });
	}
	paint(pixels, picked, color, wantsVivid);
	if (accent) paint(pixels, blue, accent, true);
}

function paint(pixels: Uint8ClampedArray, picked: Picked, color: Rgb, wantsVivid: boolean) {
	const [hue, saturation, lightness] = rgbToHsl(color);
	const lightnesses = new Array<number>(101).fill(0);
	for (const { hsl } of picked) lightnesses[Math.round(hsl[2])] += 1;
	// The middle one, not the mean: a white symbol must not move the shade of the page under it
	let left = picked.length / 2;
	const middle = lightnesses.findIndex((count) => (left -= count) <= 0);
	for (const { at, hsl } of picked) {
		// White symbols on a gray page are as neutral as the page. They stay.
		if (!wantsVivid && Math.abs(hsl[2] - middle) > 25) continue;
		const next = hslToRgb([hue, wantsVivid ? (saturation * hsl[1]) / 100 : saturation, lightness + hsl[2] - middle]);
		pixels[at] = next[0];
		pixels[at + 1] = next[1];
		pixels[at + 2] = next[2];
	}
}

const ready = new Map<string, string>();
const started = new Set<string>();
const listeners = new Set<() => void>();
let version = 0;

export const tintVersion = () => version;
export function subscribeTints(notify: () => void) {
	listeners.add(notify);
	return () => {
		listeners.delete(notify);
	};
}

function loadImage(url: string): Promise<HTMLImageElement> {
	return new Promise((resolve, reject) => {
		const image = new Image();
		image.onload = () => resolve(image);
		image.onerror = () => reject(new Error(`Could not load ${url}`));
		image.src = url;
	});
}

async function recolor(url: string, token: IconToken, color: Rgb, accent: Rgb | null): Promise<string | null> {
	const image = await loadImage(url);
	const canvas = document.createElement("canvas");
	canvas.width = image.naturalWidth;
	canvas.height = image.naturalHeight;
	const context = canvas.getContext("2d", { willReadFrequently: true });
	if (!context) return null;
	context.drawImage(image, 0, 0);
	const data = context.getImageData(0, 0, canvas.width, canvas.height);
	recolorPixels(data.data, token, color, accent);
	context.putImageData(data, 0, 0);
	const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve));
	return blob && URL.createObjectURL(blob);
}

/**
 * The icon in the color of the theme. Each image is recolored once for each color and kept, because the
 * Explorer draws the same few icons thousands of times. Until it is ready the caller gets the original.
 */
export function tintedIcon(url: string, colors: Partial<IconColors>): string {
	const token = iconTokenOf(iconNameOf(url) ?? "");
	const color = token && parseColor(colors[token] ?? "");
	if (!token || !color) return url;
	const accent = token === "icon-file" ? parseColor(colors["icon-folder"] ?? "") : null;
	const key = `${url}|${color.join()}|${accent?.join()}`;
	const done = ready.get(key);
	if (done) return done;
	if (!started.has(key)) {
		started.add(key);
		void recolor(url, token, color, accent)
			.catch(() => null)
			.then((result) => {
				if (!result) return;
				ready.set(key, result);
				version += 1;
				for (const notify of listeners) notify();
			});
	}
	return url;
}
