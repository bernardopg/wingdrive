// Render the same glass-and-light artwork at feed and article sizes.
import sharp from "sharp";
import { readFileSync } from "node:fs";
import { mkdir } from "node:fs/promises";

const dir = "public/img/blog";
await mkdir(dir, {recursive:true});
const covers = {
	"filtered-search": ["#5430dd", "#6fffe6", "lens"],
	"indexing-memory": ["#2534d2", "#72caff", "stack"],
	"resume-copy": ["#9531ac", "#ffc584", "copy"],
	"battery-indexing": ["#106b83", "#a1ffae", "battery"],
	"background-search": ["#5436bf", "#ff94de", "clock"],
	"vector-search": ["#124494", "#76e0ff", "nodes"],
	"offline-recovery": ["#7938d7", "#ffa0be", "undo"],
	"library-password": ["#3630a9", "#b99aff", "lock"],
	"wingdrive-3-14-1": ["#1263b9", "#91eeff", "cloud"],
};
const repeat = (n, f) => Array.from({length:n}, (_, i) => f(i)).join("");
const panel = (x,y,w,h) => `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="28" fill="url(#glass)" stroke="url(#edge)" stroke-width="4"/>`;
const lines = (n) => repeat(n,i=>`<path d="M-104 ${i*50-70}h${i===n-1?115:210}" stroke-width="13"/>`);
const icons = {
	lens: `<g transform="translate(-85 -20) rotate(-12)">${panel(-135,-150,285,315)}${lines(4)}</g><g transform="translate(62 -25)"><path d="M91 91l125 125" stroke-width="54" stroke="url(#edge)"/><circle r="138" fill="url(#glass)" stroke-width="25" stroke="url(#edge)"/><path d="M-83 -32Q-67 -80 -19 -87" stroke-width="10"/><path d="M-46 10l30 29 68-71" stroke-width="16"/></g>`,
	stack: repeat(6,i=>`<g transform="translate(0 ${120-i*49}) scale(1 .47) rotate(45)">${panel(-165,-165,330,330)}</g>`),
	copy: `<g transform="rotate(-12)">${panel(-220,-175,265,300)}${panel(-50,-100,265,300)}<path d="M-105 40h235m-60-60 60 60-60 60" stroke-width="24"/></g>`,
	battery: `<g transform="rotate(-12)"><path d="M210 -47v94" stroke-width="36"/>${panel(-220,-116,420,232)}<path d="M21 -174L-85 23H-8L-35 169 97 -25H12Z" fill="url(#edge)"/></g>`,
	clock: '<circle r="165" fill="url(#glass)" stroke-width="10"/><path d="M0 -108V0l85 56" stroke-width="24"/>'+repeat(12,i=>`<path transform="rotate(${i*30})" d="M0 -135v-7"/>`),
	nodes: repeat(7,i=>`<g transform="rotate(${i*360/7})"><path d="M0 0L0 -168 132 -105Z" stroke-width="3"/><circle cy="-168" r="26" fill="url(#glass)"/></g>`)+'<circle r="60" fill="url(#edge)"/>',
	undo: `<circle r="175" fill="url(#glass)" stroke-width="3"/><path d="M-93 -31A100 100 0 1 1-92 45M-99 -113v87h84" stroke-width="22"/>`,
	lock: `<path d="M-94 0v-79a94 94 0 0 1 188 0V0" stroke-width="30" stroke="url(#edge)"/>${panel(-151,-41,302,220)}<circle cy="50" r="24" fill="currentColor"/><path d="M0 60v49" stroke-width="22"/>`,
	cloud: '<path d="M-122 101a87 87 0 0 1-6-174A132 132 0 0 1 123-56a80 80 0 0 1 8 157Z" fill="url(#glass)"/><path d="M0 166V-54m-70 70 70-70 70 70" stroke-width="24"/>',
};
for (const [slug,[color,light,icon]] of Object.entries(covers)) {
	const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="630">
	<defs>
	<radialGradient id="bg"><stop stop-color="${color}"/><stop offset="1" stop-color="#100928"/></radialGradient>
	<linearGradient id="glass" x2=".8" y2="1"><stop stop-color="${light}"/><stop offset=".28" stop-color="${color}"/><stop offset=".76" stop-color="#211155"/><stop offset="1" stop-color="${color}"/></linearGradient>
	<linearGradient id="edge" x2=".6" y2="1"><stop stop-color="white"/><stop offset=".55" stop-color="${light}"/><stop offset="1" stop-color="#9273ff"/></linearGradient>
	<filter id="blur" x="-1" y="-1" width="3" height="3"><feGaussianBlur stdDeviation="18"/></filter>
	</defs>
	<rect width="1200" height="630" fill="url(#bg)"/>
	<g fill="none" stroke="${light}">${repeat(58,i=>`<path opacity="${.09+i%7*.026}" d="M-20 ${230+i*7} C380 ${-230+i*12} 710 ${900-i*8} 1230 ${65+i*7}"/>`)}</g>
	${repeat(220,i=>`<circle cx="${(Math.sin(i*37)+1)*600}" cy="${i*337%630}" r="${.4+i%4*.47}" fill="${light}" opacity=".52"/>`)}
	<g transform="translate(600 315)" fill="none" color="${light}" stroke="currentColor" stroke-linejoin="round" stroke-linecap="round" stroke-width="8">
	<g filter="url(#blur)">${icons[icon]}</g>${icons[icon]}</g></svg>`;
	for (const width of [600,1200]) {
		await sharp(Buffer.from(svg)).resize(width).webp({quality:88}).toFile(`${dir}/${slug}-${width}.webp`);
	}
}

// A release cover shows a real window of that release, cut from its documentation image, in the brand colors.
const lockup = readFileSync("../media-kit/logo/wingdrive-lockup-horizontal-dark.svg", "utf8")
	.replace(/<\?xml[^>]*\?>/, "")
	.replace(/<rect width="128" height="128"[^>]*\/>/, "")
	.replace(/<svg ([^>]*)>/, (_, attributes) => `<svg ${attributes.replace(/ (width|height)="[^"]*"/g, "")} x="60" y="52" width="398" height="80">`);

async function releaseCover(version, shot, crop) {
	const window = { left: 75, top: 178, width: 1050, height: 452 };
	const art = await sharp(shot).extract(crop).resize(window.width, window.height, { fit: "cover", position: "top" })
		.composite([{ input: Buffer.from(`<svg width="${window.width}" height="${window.height}"><rect width="${window.width}" height="${window.height + 60}" rx="24" fill="#fff"/></svg>`), blend: "dest-in" }])
		.png().toBuffer();
	const plate = Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="630">
<defs><linearGradient id="night" x2="1" y2="1"><stop stop-color="#0f0a1f"/><stop offset=".6" stop-color="#2a1a66"/><stop offset="1" stop-color="#4338ca"/></linearGradient>
<radialGradient id="violet" cx=".9" cy="0" r=".7"><stop stop-color="#8b5cf6" stop-opacity=".6"/><stop offset="1" stop-color="#8b5cf6" stop-opacity="0"/></radialGradient></defs>
<rect width="1200" height="630" fill="url(#night)"/><rect width="1200" height="630" fill="url(#violet)"/>
${lockup}
<text x="1125" y="112" text-anchor="end" font-family="Space Grotesk, sans-serif" font-size="60" font-weight="600" fill="#eeebfb">${version}</text>
<rect x="73.5" y="176.5" width="1053" height="520" rx="25" fill="#0a0614" stroke="#a78bfa" stroke-opacity=".6" stroke-width="3"/>
</svg>`);
	const cover = await sharp(plate).composite([{ input: art, left: window.left, top: window.top }]).png().toBuffer();
	for (const width of [600, 1200]) {
		await sharp(cover).resize(width).webp({ quality: 90 }).toFile(`${dir}/wingdrive-${version.replaceAll(".", "-")}-${width}.webp`);
	}
}

const kept = { left: 102, top: 152, width: 1756, height: 756 };
await releaseCover("3.17.0", "public/img/releases/317-grid.webp", kept);
await releaseCover("3.18.0", "../docs/public/WingThemeEditor.webp", kept);
await releaseCover("3.19.0", "../docs/public/WingOverview.webp", kept);
