import {Glob, plugin} from 'bun';
import {afterEach, describe, expect, it, mock} from 'bun:test';
import {basename} from 'node:path';

// Vite turns SVG imports into React components (`ReactComponent`). Bun has no
// such loader, so each SVG resolves to a stub that names its file. A layered
// icon pointing at a missing file still fails to resolve.
plugin({
	name: 'svg-react-component',
	setup(build) {
		build.onLoad({filter: /\.svg$/}, ({path}) => {
			const name = basename(path, '.svg');
			return {
				loader: 'object',
				exports: {default: path, ReactComponent: () => `svg:${name}`},
			};
		});
	},
});

// Mirror Vite's eager URL imports with the real directory contents. Keeping the
// replacement on the original lines lets Bun measure the map construction.
plugin({
	name: 'vite-eager-svg-urls',
	setup(build) {
		build.onLoad({filter: /[/\\]Extras[/\\]urls\.ts$/}, async ({path}) => {
			const source = await Bun.file(path).text();
			const match = source.match(/import\.meta\.glob<string>\(('\.\/\*\.svg'), \{\s*eager: true,\s*query: '\?url',\s*import: 'default'\s*\}\)/);
			if (!match) throw new Error('Expected the Bearded icons to use eager SVG URL imports');
			const files = await Array.fromAsync(new Glob('*.svg').scan({cwd: import.meta.dir + '/../svgs/ext/Extras'}));
			const entries = files.map(name => ["./" + name, "/assets/" + name]);
			const replacement = [
				'Object.fromEntries(',
				JSON.stringify(entries),
				'.map(([key, url]) => [key,',
				'url])',
				')',
			].join('\n');
			return {loader: 'ts', contents: source.replace(match[0], replacement)};
		});
	},
});

const {createElement, Suspense} = await import('react');
const {renderToReadableStream} = await import('react-dom/server');
const icons = await import('../icons');
const {LayeredIcons} = await import('../svgs/ext');
const brands = await import('../svgs/brands');
const images = await import('../images');
await import('../videos');
const util = await import('../util');
const mobile = await import('../util/mobile');
const {sounds} = await import('../sounds');
const {beardedIconUrls} = await import('../svgs/ext/Extras/urls');

/** Renders lazy components to HTML once every one of them has loaded. */
async function renderAll(components: Array<Parameters<typeof createElement>[0]>) {
	const stream = await renderToReadableStream(
		createElement(Suspense, {fallback: 'loading'}, ...components.map((c, i) => createElement(c, {key: i}))),
	);
	await stream.allReady;
	return new Response(stream).text();
}

describe('layered and brand icons', () => {
	it('load the SVG named after each extension', async () => {
		for (const [kind, set] of Object.entries(LayeredIcons)) {
			const entries = Object.entries(set!);
			expect(entries.length).toBeGreaterThan(0);
			const html = await renderAll(entries.map(([, component]) => component));
			for (const [extension] of entries) expect(html).toContain(`svg:${extension}`);
			expect(kind === 'Code' || kind === 'Extras').toBe(true);
		}
	});

	it('load every brand logo', async () => {
		const entries = Object.entries(brands).filter(([, c]) => typeof c === 'object');
		const html = await renderAll(entries.map(([, component]) => component as Parameters<typeof createElement>[0]));
		for (const [name] of entries) expect(html).toContain(`svg:${name}`);
	});
});

describe('static assets', () => {
	it('exports icon and image URLs', () => {
		expect(String(icons.Folder)).toContain('Folder');
		expect(String(images.WingDriveLogo)).toContain('WingDriveLogo');
	});

	it('uses extensionless keys for the desktop SVG URLs', async () => {
		const files = await Array.fromAsync(new Glob('*.svg').scan({cwd: import.meta.dir + '/../svgs/ext/Extras'}));
		expect(files.length).toBeGreaterThan(0);
		expect(Object.keys(beardedIconUrls).sort()).toEqual(files.map(name => basename(name, '.svg')).sort());
		expect(beardedIconUrls.zip).toBe('/assets/zip.svg');
		expect(beardedIconUrls['zip.svg']).toBeUndefined();
	});
});

for (const [name, mod] of [
	['util', util],
	['util/mobile', mobile],
] as const) {
	describe(name, () => {
		it('lists icon names without themed variants', () => {
			expect(mod.iconNames.Folder).toBe('Folder');
			expect(Object.keys(mod.iconNames).some((k) => k.includes('_'))).toBe(false);
		});

		it('picks the light variant only when one exists', () => {
			expect(mod.getIconByName('Folder', true)).toBe(icons.Folder);
			expect(mod.getIconByName('Folder')).toBe(icons.Folder_Light);
			// No AmazonS3_Light exists, so light mode falls back to the dark icon.
			expect(mod.getIconByName('AmazonS3')).toBe(icons.AmazonS3);
		});

		it('resolves file icons by extension, kind and theme', () => {
			expect(mod.getIcon('Document', true, null, true)).toBe(icons.Folder);
			expect(mod.getIcon('Document', false, null, true)).toBe(icons.Folder_Light);
			expect(mod.getIcon('Document', true, 'PDF')).toBe(icons.Document_pdf);
			expect(mod.getIcon('Document', false, 'pdf')).toBe(icons.Document_pdf_Light);
			expect(mod.getIcon('Image', false, 'zzz')).toBe(icons.Image_Light);
			expect(mod.getIcon('Image', true)).toBe(icons.Image);
			expect(mod.getIcon('AmazonS3', false)).toBe(icons.AmazonS3);
			expect(mod.getIcon('NoSuchKind', true)).toBe(icons.Document);
			expect(mod.getIcon('NoSuchKind', false)).toBe(icons.Document_Light);
		});

		it('finds layered icons by kind, falling back to Extras', () => {
			expect(mod.getLayeredIcon('Code', 'ts')).toBe(LayeredIcons.Code!.ts);
			expect(mod.getLayeredIcon('Code', 'zip')).toBe(LayeredIcons.Extras!.zip);
			expect(mod.getLayeredIcon('Unknown', 'zip')).toBe(LayeredIcons.Extras!.zip);
			expect(mod.getLayeredIcon('', 'zip')).toBe(LayeredIcons.Extras!.zip);
			expect(mod.getLayeredIcon('Code')).toBeNull();
		});

		it('maps file names before extensions to bearded icons', () => {
			expect(mod.getBeardedIcon('json', 'Webpack.Test.Conf.TS')).toBe('webpack');
			expect(mod.getBeardedIcon('.WAV')).toBe('audiowav');
			expect(mod.getBeardedIcon('not-an-extension')).toBeNull();
			expect(mod.getBeardedIcon(null, 'unknown-file')).toBeNull();
			expect(mod.getBeardedIcon()).toBeNull();
		});

		it('returns the 20px variant when it exists', () => {
			expect(mod.getIcon20('Image', true)).toBe(icons.Folder20);
			expect(mod.getIcon20('Album')).toBe(icons.Album20);
			expect(mod.getIcon20('NoSuchKind')).toBeNull();
		});
	});
}

describe('toLightIcon', () => {
	it('swaps a dark icon URL for its light variant', () => {
		expect(util.toLightIcon(String(icons.Folder))).toBe(String(icons.Folder_Light));
		expect(util.toLightIcon('https://example.com/other.png')).toBe('https://example.com/other.png');
	});
});

describe('sounds', () => {
	const OriginalAudio = globalThis.Audio;
	afterEach(() => {
		globalThis.Audio = OriginalAudio;
	});

	function fakeAudio(canPlayOgg: boolean, play: () => Promise<void>) {
		const created: Array<{src: string; volume: number}> = [];
		class FakeAudio {
			src = '';
			volume = 1;
			constructor() {
				created.push(this);
			}
			canPlayType(type: string) {
				return canPlayOgg && type.startsWith('audio/ogg') ? 'probably' : '';
			}
			play() {
				return play();
			}
		}
		globalThis.Audio = FakeAudio as unknown as typeof Audio;
		return created;
	}

	it('plays OGG when supported and MP3 otherwise, at each sound volume', () => {
		let created = fakeAudio(true, () => Promise.resolve());
		sounds.copy();
		expect(created[0]!.src).toContain('copy.ogg');
		expect(created[0]!.volume).toBe(0.3);

		created = fakeAudio(false, () => Promise.resolve());
		for (const play of Object.values(sounds)) play();
		expect(created.map((a) => basename(a.src))).toEqual([
			'copy.mp3',
			'startup.mp3',
			'pairing.mp3',
			'splat.mp3',
			'splat-trigger.mp3',
			'job-done.mp3',
		]);
	});

	it('warns instead of throwing when playback is blocked', async () => {
		fakeAudio(true, () => Promise.reject(new Error('autoplay blocked')));
		const warn = mock(() => {});
		const original = console.warn;
		console.warn = warn;
		try {
			sounds.jobDone();
			await new Promise((r) => setTimeout(r, 0));
		} finally {
			console.warn = original;
		}
		expect(warn).toHaveBeenCalledTimes(1);
	});
});
