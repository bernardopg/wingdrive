// Converts raw generated art into web-ready AVIF/WebP sizes. Screenshots come from scripts/doc-images, at the root of
// the repository, which also puts the WingDrive frame around them.
import sharp from "sharp";
import { readdirSync, mkdirSync } from "node:fs";
import { join, parse } from "node:path";

const jobs = [
	{ dir: "raw-assets/gen", out: "public/img/art", widths: [640, 1280, 1920] },
];
for (const job of jobs) {
	mkdirSync(job.out, { recursive: true });
	for (const file of readdirSync(job.dir)) {
		if (!/\.(png|webp)$/.test(file)) continue;
		const { name } = parse(file);
		const src = sharp(join(job.dir, file));
		const meta = await src.metadata();
		for (const w of job.widths) {
			if (w > meta.width * 1.25) continue;
			const width = Math.min(w, meta.width);
			const base = join(job.out, `${name}-${w}`);
			await sharp(join(job.dir, file)).resize({ width }).avif({ quality: 58, effort: 6 }).toFile(`${base}.avif`);
			await sharp(join(job.dir, file)).resize({ width }).webp({ quality: 82 }).toFile(`${base}.webp`);
		}
		console.log("ok", name, meta.width, meta.height);
	}
}
