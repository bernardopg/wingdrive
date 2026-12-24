#!/usr/bin/env bun
// Puts the WingDrive frame around documentation images and refuses the ones without it.
//
//   bun scripts/doc-images/brand.mjs add <capture> <output.webp> [--kind window|panel|phone|store]
//   bun scripts/doc-images/brand.mjs svg <chart.svg>
//   bun scripts/doc-images/brand.mjs check
//
// `manifest.json` holds the digest of each image that this tool wrote, so a picture that was dropped in or edited by
// hand fails `check`, which CI runs. The rule for authors is in AGENTS.md, "Documentation Images".
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { basename, extname, join, relative, resolve } from "node:path";

const root = resolve(import.meta.dirname, "../..");
const manifestPath = join(root, "scripts/doc-images/manifest.json");
const manifest = existsSync(manifestPath) ? JSON.parse(readFileSync(manifestPath, "utf8")) : { images: {}, exempt: {} };
const digest = (path) => createHash("sha256").update(readFileSync(path)).digest("hex");

/** Where a reader meets an image. App icons, the logo and the media kit are the brand itself. */
export const COVERED = [
	/^docs\/(?!logo\/|public\/favicon).*\.(png|jpe?g|webp|avif|gif|svg)$/,
	/^fastlane\/metadata\/.*Screenshots\/.*\.(png|jpe?g)$/,
	/^website\/public\/img\/(docs|shots|releases|adapters)\/.*\.(png|jpe?g|webp|avif|gif|svg)$/,
	/^website\/public\/img\/[^/]+\.(png|jpe?g|webp|avif|gif|svg)$/,
];

/** Width of the content in the finished image, the room around it and how round its corners are. */
const KINDS = {
	window: { width: 1760, height: 1760, radius: 18, canvas: 1960 },
	panel: { width: 1500, height: 1160, radius: 18, canvas: 1960 },
	phone: { width: 620, height: 1160, radius: 44, canvas: 960 },
	/** A phone for the app stores, which take at most 2:1 and no transparency. */
	store: { width: 760, height: 1560, radius: 48, canvas: 1080 },
};
const PAD = 100;
const HEADER = 150;

export function save() {
	const sorted = (record) => Object.fromEntries(Object.entries(record).sort(([a], [b]) => a.localeCompare(b)));
	writeFileSync(manifestPath, `${JSON.stringify({ images: sorted(manifest.images), exempt: sorted(manifest.exempt) }, null, "\t")}\n`);
}

const logo = (name) => readFileSync(join(root, `media-kit/logo/${name}.svg`), "utf8");
/** A media kit logo as a nested <svg>, without its dark tile. `prefix` keeps its gradient ids apart from another copy. */
const nested = (name, prefix, box) =>
	logo(name)
		.replace(/<\?xml[^>]*\?>/, "")
		.replace(/<svg ([^>]*)>/, (_, attributes) => `<svg ${attributes.replace(/ (width|height)="[^"]*"/g, "")} ${box}>`)
		.replace(/<title>.*?<\/title>/, "")
		.replace(/<rect width="128" height="128"[^>]*\/>/, "")
		.replace(/id="([^"]+)"/g, `id="${prefix}$1"`)
		.replace(/url\(#([^)]+)\)/g, `url(#${prefix}$1)`);

export async function add(capture, output, kind) {
	const { width: maxWidth, height: maxHeight, radius, canvas } = KINDS[kind];
	const sharp = createRequire(join(root, "website/package.json"))("sharp");
	const shot = sharp(capture);
	const { width: from, height: tall } = await shot.metadata();
	// A capture is never enlarged by more than half: take it at a scale of 2.
	const scale = Math.min(maxWidth / from, maxHeight / tall, 1.5);
	const width = Math.round(from * scale);
	const height = Math.round(tall * scale);
	const total = height + HEADER + PAD;
	const left = Math.round((canvas - width) / 2);
	const rounded = `<rect x="0" y="0" width="${width}" height="${height}" rx="${radius}"`;
	const window = await shot
		.resize({ width, height, fit: "fill", kernel: "lanczos3" })
		.composite([{ input: Buffer.from(`<svg width="${width}" height="${height}">${rounded} fill="#fff"/></svg>`), blend: "dest-in" }])
		.png()
		.toBuffer();
	const back = `<svg xmlns="http://www.w3.org/2000/svg" width="${canvas}" height="${total}">
		<defs>
			<linearGradient id="night" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#0f0a1f"/><stop offset="1" stop-color="#1b1140"/></linearGradient>
			<radialGradient id="violet" cx="0.88" cy="0.04" r="0.75"><stop offset="0" stop-color="#8b5cf6" stop-opacity="0.5"/><stop offset="1" stop-color="#8b5cf6" stop-opacity="0"/></radialGradient>
			<radialGradient id="indigo" cx="0.05" cy="1" r="0.75"><stop offset="0" stop-color="#4338ca" stop-opacity="0.55"/><stop offset="1" stop-color="#4338ca" stop-opacity="0"/></radialGradient>
			<filter id="soft" x="-20%" y="-20%" width="140%" height="150%"><feGaussianBlur stdDeviation="28"/></filter>
		</defs>
		<rect width="100%" height="100%" fill="url(#night)"/><rect width="100%" height="100%" fill="url(#violet)"/><rect width="100%" height="100%" fill="url(#indigo)"/>
		<g opacity="0.14">${nested("wingdrive-mark", "big", `x="${canvas - 470}" y="-90" width="520" height="520"`)}</g>
		<rect x="${left}" y="${HEADER + 26}" width="${width}" height="${height}" rx="${radius}" fill="#05040b" opacity="0.75" filter="url(#soft)"/>
		${nested("wingdrive-lockup-horizontal-dark", "logo", `x="${kind === "phone" || kind === "store" ? (canvas - 318) / 2 : left}" y="${(HEADER - 64) / 2}" width="318" height="64"`)}
	</svg>`;
	const edge = `<svg width="${width + 4}" height="${height + 4}"><rect x="1.5" y="1.5" width="${width + 1}" height="${height + 1}" rx="${radius + 1}" fill="none" stroke="#a78bfa" stroke-opacity="0.45" stroke-width="2"/></svg>`;
	const image = await sharp(Buffer.from(back))
		.composite([
			{ input: window, left, top: HEADER },
			{ input: Buffer.from(edge), left: left - 2, top: HEADER - 2 },
		])
		.png()
		.toBuffer();
	const target = resolve(output);
	await write(sharp, image, target, canvas, kind);
	const name = basename(target, extname(target));
	// The website serves the shots of docs/public in two sizes and two formats.
	if (relative(root, target).startsWith("docs/public/")) {
		for (const size of [800, 1600]) {
			for (const format of ["avif", "webp"]) {
				await write(sharp, image, join(root, `website/public/img/shots/${name}-${size}.${format}`), size, kind);
			}
		}
	}
}

async function write(sharp, image, target, width, kind) {
	const picture = sharp(image).resize({ width });
	const format = extname(target);
	if (format === ".avif") picture.avif({ quality: 60, effort: 4 });
	else if (format === ".webp") picture.webp({ quality: 88 });
	else if (kind === "store") picture.removeAlpha().png({ compressionLevel: 9 });
	else if (format === ".png") picture.png({ compressionLevel: 9, palette: true, quality: 92 });
	else throw new Error(`write .webp, .avif or .png, not ${target}`);
	await picture.toFile(target);
	record(target, kind);
}

function record(target, kind) {
	const path = relative(root, target);
	if (path.startsWith("..")) return;
	manifest.images[path] = { kind, sha256: digest(target) };
	console.log("ok", path);
}

/** A chart is drawn in the brand colors already, so it only gets the mark. */
function chart(path) {
	const target = resolve(path);
	const source = readFileSync(target, "utf8").replace(/\n?\s*<g data-brand="wingdrive">[\s\S]*?<!--brand--><\/g>/, "");
	const [, , width] = /viewBox="([\d.]+ [\d.]+) ([\d.]+) [\d.]+"/.exec(source) ?? [];
	if (!width) throw new Error(`${path} has no viewBox`);
	const mark = nested("wingdrive-lockup-horizontal-dark", "logo", `x="${width - 130}" y="16" width="109" height="22"`);
	writeFileSync(target, source.replace(/\s*<\/svg>\s*$/, `\n  <g data-brand="wingdrive">${mark}<!--brand--></g>\n</svg>\n`));
	record(target, "chart");
}

function check() {
	const tracked = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "docs", "fastlane", "website/public/img"], { cwd: root, encoding: "utf8" })
		.split("\0")
		.filter((path) => existsSync(join(root, path)) && COVERED.some((pattern) => pattern.test(path)));
	const problems = [];
	for (const path of tracked) {
		if (manifest.exempt[path]) continue;
		const known = manifest.images[path];
		if (!known) problems.push(`${path}: has no WingDrive frame`);
		else if (known.sha256 !== digest(join(root, path))) problems.push(`${path}: changed outside scripts/doc-images/brand.mjs`);
	}
	for (const path of [...Object.keys(manifest.images), ...Object.keys(manifest.exempt)]) {
		if (!tracked.includes(path)) problems.push(`${path}: is in the manifest but not in the repository`);
	}
	if (problems.length) {
		console.error(`${problems.join("\n")}\n\nFrame each image from its capture: bun scripts/doc-images/brand.mjs add <capture> <output>. See AGENTS.md, "Documentation Images".`);
		process.exit(1);
	}
	console.log(`${tracked.length} documentation images carry the WingDrive frame`);
}

// Not import.meta.main: an older Node does not know it, and would then skip the check without a word
if (resolve(process.argv[1] ?? "") === import.meta.filename) {
	const [command, ...rest] = process.argv.slice(2);
	const at = rest.indexOf("--kind");
	const kind = at < 0 ? "window" : rest.splice(at, 2)[1];
	if (command === "check") check();
	else if (command === "add" && rest.length === 2 && KINDS[kind]) {
		await add(rest[0], rest[1], kind);
		save();
	} else if (command === "svg" && rest.length) {
		rest.forEach(chart);
		save();
	} else {
		console.error("usage: brand.mjs add <capture> <output> [--kind window|panel|phone|store] | svg <chart.svg>... | check");
		process.exit(2);
	}
}
