#!/usr/bin/env bun
// Fills a folder with the sample files that documentation screenshots show. The same files come out every time, and
// none of them belongs to a person: bun scripts/doc-images/demo-home.mjs <folder>
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, readdirSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "../..");
const sharp = createRequire(join(root, "website/package.json"))("sharp");
const home = resolve(process.argv[2] ?? "");
if (!process.argv[2]) throw new Error("usage: demo-home.mjs <folder>");

function random(seed) {
	let state = seed * 2654435761;
	return () => {
		state = (state + 0x6d2b79f5) | 0;
		let t = Math.imul(state ^ (state >>> 15), 1 | state);
		t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
		return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
	};
}
const mix = (a, b, t) =>
	`#${[1, 3, 5].map((i) => Math.round(parseInt(a.slice(i, i + 2), 16) * (1 - t) + parseInt(b.slice(i, i + 2), 16) * t).toString(16).padStart(2, "0")).join("")}`;

/** A landscape of ridges that fade into the sky. */
function landscape(seed, { sky, far, near, sun, stars = 0, water = false }, width, height) {
	const next = random(seed);
	const layers = 6;
	const horizon = height * 0.46;
	const ridges = Array.from({ length: layers }, (_, layer) => {
		const depth = layer / (layers - 1);
		const level = horizon + depth * height * 0.4;
		const waves = Array.from({ length: 5 }, (_, i) => [((next() + 0.35) * height * 0.09) / (i + 1), (i + 1) * (1.2 + next() * 1.6), next() * 6.3]);
		const points = Array.from({ length: 97 }, (_, i) => {
			const x = i / 96;
			const y = waves.reduce((sum, [size, rate, shift]) => sum - Math.abs(Math.sin(x * rate * 3.14 + shift)) * size, level);
			return `${(x * width).toFixed(1)},${y.toFixed(1)}`;
		});
		return `<polygon points="0,${height} ${points.join(" ")} ${width},${height}" fill="${mix(far, near, depth)}"/>`;
	});
	const dots = Array.from({ length: stars }, () => `<circle cx="${next() * width}" cy="${next() * horizon}" r="${0.6 + next() * 2}" fill="#fff" opacity="${0.3 + next() * 0.7}"/>`);
	const sunX = width * (0.25 + next() * 0.5);
	const sunY = height * (0.2 + next() * 0.16);
	return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"><defs>
		<linearGradient id="s" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${sky[0]}"/><stop offset="0.32" stop-color="${sky[1]}"/><stop offset="0.6" stop-color="${sky[2]}"/></linearGradient>
		<radialGradient id="g"><stop offset="0" stop-color="${sun}" stop-opacity="0.85"/><stop offset="1" stop-color="${sun}" stop-opacity="0"/></radialGradient>
		<linearGradient id="w" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${sky[2]}" stop-opacity="0.9"/><stop offset="1" stop-color="${sky[0]}"/></linearGradient></defs>
		<rect width="100%" height="100%" fill="url(#s)"/>${dots.join("")}
		<circle cx="${sunX}" cy="${sunY}" r="${height * 0.34}" fill="url(#g)"/><circle cx="${sunX}" cy="${sunY}" r="${height * 0.05}" fill="${sun}"/>
		${(water ? ridges.slice(0, 3) : ridges).join("")}
		${water ? `<rect y="${height * 0.63}" width="100%" height="37%" fill="url(#w)"/>${Array.from({ length: 34 }, () => `<rect x="${next() * width}" y="${height * (0.65 + next() * 0.34)}" width="${40 + next() * 260}" height="2" rx="1" fill="#fff" opacity="${0.06 + next() * 0.18}"/>`).join("")}` : ""}
	</svg>`;
}

const LOOKS = {
	dusk: { sky: ["#1b1140", "#7c3aed", "#f0a6ca"], far: "#8b6fc9", near: "#140d29", sun: "#ffe3c2" },
	night: { sky: ["#05040b", "#171030", "#4338ca"], far: "#3b2f7d", near: "#07050f", sun: "#ede9fe", stars: 160 },
	dawn: { sky: ["#3b4a8f", "#e58fa7", "#ffd9a8"], far: "#b98aa6", near: "#2b1c3f", sun: "#fff3d6" },
	coast: { sky: ["#1f3a6e", "#5f8fd0", "#f6d9c4"], far: "#5b77ab", near: "#1a2747", sun: "#fff6e0", water: true },
	forest: { sky: ["#254a4c", "#7bb5a0", "#efe6c0"], far: "#6d9c86", near: "#0f2a26", sun: "#fdf6d0" },
	desert: { sky: ["#5a2a55", "#dd6b4d", "#ffd08a"], far: "#c96a4a", near: "#3a1626", sun: "#fff0c9" },
	lake: { sky: ["#241a57", "#8b5cf6", "#fbc6d8"], far: "#7a63bd", near: "#1b1140", sun: "#fff0f5", water: true },
	snow: { sky: ["#51689c", "#b4c7ea", "#f5f3ff"], far: "#cfdaf0", near: "#5c6f9c", sun: "#ffffff" },
};
const PHOTOS = [
	["Pictures/Azores/Crater lake.jpg", "lake", 11], ["Pictures/Azores/Coast road.jpg", "coast", 12], ["Pictures/Azores/Last light.jpg", "dusk", 13],
	["Pictures/Azores/Tea fields.jpg", "forest", 14], ["Pictures/Azores/Night sky.jpg", "night", 15], ["Pictures/Azores/Harbor at dawn.jpg", "dawn", 16],
	["Pictures/Azores/South cliffs.jpg", "coast", 17], ["Pictures/Azores/Cedar ridge.jpg", "forest", 18], ["Pictures/Azores/Red canyon.jpg", "desert", 19],
	["Pictures/Azores/High pass.jpg", "snow", 20], ["Pictures/Azores/Quiet bay.jpg", "lake", 21], ["Pictures/Azores/Milky Way.jpg", "night", 22],
	["Pictures/Mountains/First snow.jpg", "snow", 31], ["Pictures/Mountains/Ridge at dusk.jpg", "dusk", 32], ["Pictures/Mountains/Dry valley.jpg", "desert", 33],
	["Pictures/Mountains/Camp at night.jpg", "night", 34], ["Pictures/Aurora cover.jpg", "night", 41], ["Pictures/Studio wall.jpg", "dawn", 42],
	["Pictures/Desk background.png", "dusk", 43],
];

const text = (path, body) => {
	const target = join(home, path);
	mkdirSync(dirname(target), { recursive: true });
	writeFileSync(target, body);
};
// Sizes that look like real files, without the disk use of real files.
const blob = (path, kilobytes, seed) => {
	const next = random(seed);
	text(path, Buffer.from(Array.from({ length: kilobytes * 1024 }, () => Math.floor(next() * 256))));
};

for (const folder of ["Pictures", "Documents", "Projects", "Music", "Videos", "Downloads"]) {
	rmSync(join(home, folder), { recursive: true, force: true });
	mkdirSync(join(home, folder), { recursive: true });
}
await Promise.all(
	PHOTOS.map(async ([path, look, seed]) => {
		mkdirSync(dirname(join(home, path)), { recursive: true });
		const image = sharp(Buffer.from(landscape(seed, LOOKS[look], 2400, 1600)));
		await (path.endsWith(".png") ? image.png({ compressionLevel: 6 }) : image.jpeg({ quality: 88 })).toFile(join(home, path));
	})
);

text("Documents/Trip plan.md", "# Azores in May\n\n- Ferry on day two\n- Book the crater walk\n- Copy the photos to both drives\n");
text("Documents/Reading list.md", "# Reading list\n\n1. A field guide to lakes\n2. The long ridge\n3. Notes on light\n");
text("Documents/Budget 2026.csv", `month,planned,spent\n${["January", "February", "March", "April", "May"].map((month, i) => `${month},${900 + i * 40},${860 + i * 55}`).join("\n")}\n`);
const pdf = (title) => {
	const stream = `BT /F1 24 Tf 72 720 Td (${title}) Tj ET`;
	return `%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>endobj\n4 0 obj<</Length ${stream.length}>>stream\n${stream}\nendstream endobj\n5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\ntrailer<</Root 1 0 R>>\n`;
};
text("Documents/Contract.pdf", pdf("Contract"));
text("Documents/Invoices/Invoice 014.pdf", pdf("Invoice 014"));
text("Documents/Invoices/Invoice 015.pdf", pdf("Invoice 015"));
blob("Documents/Portfolio.zip", 5200, 1);
blob("Music/Low Tide.flac", 9400, 2);
blob("Music/Paper Boats.mp3", 4100, 3);
blob("Music/Second Ridge.mp3", 3800, 4);
blob("Videos/Ferry.mp4", 14800, 5);
blob("Videos/Crater walk.mp4", 11200, 6);
blob("Downloads/Field recorder manual.zip", 2300, 7);

// What the adapters read: an Obsidian vault and two coding sessions.
const NOTES = {
	"Garden plan": "Raised beds along the south wall. See [[Tomatoes]] and [[Watering]].\n\n- [x] Order soil\n- [ ] Build the trellis\n",
	Tomatoes: "Sow indoors in March, plant out after the last frost.\n\n- 45 cm between plants\n- Water at the base, never the leaves\n- Pinch the side shoots every week\n\nBest last year: the small yellow ones. #garden #food\n",
	Watering: "Early morning, every second day in July. The rain barrel holds 200 liters. #garden\n",
	"Seed swap": "Saturday at ten, library courtyard. Bring beans and marigolds. #garden #people\n",
	"Bread log": "78% water, 18 hours in the cold. The crust was better with steam. #food\n",
	"Books to borrow": "- A field guide to lakes\n- Notes on light\n",
};
text("Documents/Garden notes/.obsidian/app.json", "{}\n");
text(".config/obsidian/obsidian.json", JSON.stringify({ vaults: { "5a6d706c65": { path: "/home/sam/Documents/Garden notes", ts: 1779267600000, open: true } } }));
Object.entries(NOTES).forEach(([name, body], i) => {
	text(`Documents/Garden notes/${name}.md`, `---\ncreated: 2026-0${3 + (i % 4)}-1${i}\n---\n\n${body}`);
	const written = new Date(Date.UTC(2026, 2 + (i % 4), 10 + i, 9, 30));
	utimesSync(join(home, `Documents/Garden notes/${name}.md`), written, written);
});
const SESSIONS = [
	["aurora-site", "Add a caption to each photo", "2026-11-28", "Read the caption from the photo file and show it under the picture.", "Done. Gallery reads the caption and falls back to the file name when there is none."],
	["aurora-site", "Make the gallery faster", "2026-11-26", "The gallery takes three seconds to open with 400 photos.", "It decoded every photo at once. It now decodes the ones on the screen, and opens in 200 ms."],
	["parser", "Fix the last line", "2026-11-24", "The parser drops the last line of a file. The test server takes token=sample-0001.", "Found it: the loop stops one line early. The test covers a file without a final line break."],
];
SESSIONS.forEach(([folder, title, day, question, answer], i) => {
	const cwd = `/home/sam/Projects/${folder}`;
	const sessionId = `sample-${i + 1}`;
	const lines = [
		{ type: "custom-title", customTitle: title, sessionId },
		{ type: "user", isSidechain: false, timestamp: `${day}T10:00:00.000Z`, cwd, gitBranch: "main", sessionId, message: { role: "user", content: question } },
		{ type: "assistant", isSidechain: false, timestamp: `${day}T10:04:00.000Z`, cwd, message: { role: "assistant", content: [{ type: "text", text: answer }] } },
	];
	text(`.claude/projects/${cwd.replaceAll("/", "-")}/${sessionId}.jsonl`, `${lines.map((line) => JSON.stringify(line)).join("\n")}\n`);
});

const project = "Projects/aurora-site";
text(`${project}/README.md`, "# Aurora\n\nA small site for trip photos.\n");
text(`${project}/package.json`, '{\n  "name": "aurora-site",\n  "type": "module"\n}\n');
text(`${project}/src/index.ts`, 'import { Gallery } from "./components/Gallery";\n\nnew Gallery("photos").open();\n');
text(`${project}/src/components/Gallery.tsx`, "export class Gallery {\n  constructor(readonly name: string) {}\n  open() {}\n}\n");
text(`${project}/src/components/Header.tsx`, "export const Header = () => <header>Aurora</header>;\n");
text(`${project}/src/components/Footer.tsx`, "export const Footer = () => <footer>2026</footer>;\n");
text(`${project}/src/styles/theme.css`, ":root {\n  --violet: #8b5cf6;\n}\n");
text(`${project}/public/robots.txt`, "User-agent: *\nAllow: /\n");
text(`${project}/index.html`, "<!doctype html>\n<title>Aurora</title>\n<div id=\"app\"></div>\n<script type=\"module\" src=\"/src/index.ts\"></script>\n");
text(`${project}/tsconfig.json`, '{\n  "compilerOptions": {\n    "strict": true,\n    "jsx": "react-jsx"\n  }\n}\n');
text(`${project}/LICENSE`, "Sample license. Use the photos as you like.\n".repeat(20));
text(`${project}/docs/Roadmap.md`, "# Roadmap\n\n- Captions\n- Map of the trip\n- Print view\n");
copyFileSync(join(home, "Pictures/Aurora cover.jpg"), join(home, `${project}/public/aurora-cover.jpg`));
const git = (...args) =>
	execFileSync("git", ["-C", join(home, project), "-c", "user.name=Sam", "-c", "user.email=sam@example.com", "-c", "commit.gpgsign=false", ...args], { stdio: "ignore" });
git("init", "-b", "main");
git("add", ".");
git("commit", "-m", "Start the gallery");
text(`${project}/src/components/Header.tsx`, "export const Header = () => <header><h1>Aurora</h1></header>;\n");
text(`${project}/src/components/Nav.tsx`, "export const Nav = () => <nav />;\n");
text(`${project}/README.md`, "# Aurora\n\nA small site for trip photos.\n\nRun `bun dev` and open the page.\n");

// Dates in the past, apart from each other, so that lists and sections have something to sort.
PHOTOS.forEach(([path], i) => {
	const taken = new Date(Date.UTC(2026, 4 + Math.floor(i / 7), 3 + ((i * 5) % 24), 9 + (i % 9), (i * 13) % 60));
	utimesSync(join(home, path), taken, taken);
});
const everything = readdirSync(home, { recursive: true }).filter((path) => /^(Documents|Projects|Music|Videos|Downloads)\b/.test(path) && !/\/\.|Garden notes/.test(path));
everything.sort().forEach((path, i) => {
	const saved = new Date(Date.UTC(2026, 9 + (i % 3), 2 + ((i * 7) % 19), 8 + (i % 10), (i * 17) % 60));
	utimesSync(join(home, path), saved, saved);
});
console.log(`Sample files are in ${home}`);
