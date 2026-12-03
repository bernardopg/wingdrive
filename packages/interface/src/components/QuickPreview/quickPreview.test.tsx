import {afterEach, beforeEach, describe, expect, test} from 'bun:test';
import type {File, WingPath} from '@wingdrive/ts-client';
import {
	cleanup,
	button,
	click,
	fakeDaemon,
	fakePlatform,
	fileFixture,
	mount,
	press,
	settle,
	waitFor,
	waitForText,
	type Answer
} from '../../__tests__/harness';
import {explorerUrl, mountApp} from '../../__tests__/appHarness';
import type {Platform} from '../../contexts/PlatformContext';

const {QuickPreview} = await import('./QuickPreview');
const {MetadataPanel} = await import('./MetadataPanel');
const {Toaster} = await import('@wingdrive/primitives');

const at = (path: string, device = 'laptop'): WingPath => ({Physical: {device_slug: device, path}});
const folder = at('/home/user/Documents');

const beach = fileFixture({
	name: 'beach',
	extension: 'jpg',
	content_kind: 'image',
	wing_path: at('/home/user/Documents/beach.jpg'),
	content_identity: {
		uuid: 'content-beach',
		kind: 'image',
		content_hash: 'aa',
		integrity_hash: null,
		mime_type_id: null,
		text_content: null,
		total_size: 2048,
		entry_count: 1,
		first_seen_at: '2026-01-01T00:00:00Z',
		last_verified_at: '2026-01-01T00:00:00Z'
	},
	sidecars: ['grid@2x', 'detail@1x', 'grid@1x'].map((variant, id) => ({
		id,
		content_uuid: 'content-beach',
		kind: 'thumb',
		variant,
		format: 'webp',
		status: 'ready',
		size: 1,
		created_at: '2026-01-01T00:00:00Z',
		updated_at: '2026-01-01T00:00:00Z'
	}))
});
const notes = fileFixture({name: 'notes', extension: 'txt', content_kind: 'text', size: 18, wing_path: at('/home/user/Documents/notes.txt')});
const blob = fileFixture({name: 'blob', extension: 'bin', content_kind: 'unknown', size: 64, wing_path: at('/home/user/Documents/blob.bin')});
const clip = fileFixture({name: 'clip', extension: 'mp4', content_kind: 'video', wing_path: at('/home/user/Documents/clip.mp4')});
const song = fileFixture({name: 'song', extension: 'mp3', content_kind: 'audio', wing_path: at('/home/user/Documents/song.mp3')});
const photos = fileFixture({name: 'Photos', extension: null, kind: 'Directory', content_kind: 'unknown', wing_path: at('/home/user/Documents/Photos')});
/** Same path as `notes`, but on the homelab server. */
const remoteNotes = fileFixture({
	name: 'server-notes',
	extension: 'txt',
	content_kind: 'text',
	is_local: false,
	wing_path: at('/home/user/Documents/notes.txt', 'homelab')
});

describe('preview metadata', () => {
	test('shows camera exposure, file size and the full local path', async () => {
		const picture = {
			...beach,
			image_media_data: {
				uuid: 'image-data', width: 3000, height: 2000, blurhash: null, date_taken: null,
				latitude: null, longitude: null, camera_make: 'Fujifilm', camera_model: 'X-T5',
				lens_model: null, focal_length: '35', aperture: '2.8', shutter_speed: '1/125',
				iso: 400, orientation: null, color_space: null, color_profile: null, bit_depth: null,
				artist: null, copyright: null, description: null
			}
		} satisfies File;
		const view = await mount(<MetadataPanel file={picture} onClose={() => {}} offsetRight={240} />);
		for (const text of ['3000 × 2000', 'Fujifilm', '35mm', 'ƒ/2.8', '1/125s', 'ISO 400', '2 KB', '/home/user/Documents/beach.jpg']) {
			expect(view.text()).toContain(text);
		}
		expect(view.host.querySelector('aside')?.style.right).toBe('240px');
	}, 15_000);

	test('rounds duration across a minute boundary and shows the audio codec', async () => {
		const audio = {
			...song,
			audio_media_data: {
				uuid: 'audio-data', duration_seconds: 59.6, bit_rate: null, sample_rate: null,
				channels: null, codec: 'MP3', title: null, artist: null, album: null,
				album_artist: null, genre: null, year: null, track_number: null, disc_number: null,
				composer: null, publisher: null, copyright: null
			}
		} satisfies File;
		const view = await mount(<MetadataPanel file={audio} onClose={() => {}} />);
		expect(view.text()).toContain('MP3');
		expect(view.text()).toContain('1:00');
		expect(view.text()).not.toContain('0:60');
	}, 15_000);

	test('rolls back the favorite button if the daemon rejects the change', async () => {
		const daemon = fakeDaemon({
			'action:metadata.set_favorite.input': () => {throw new Error('read-only library');}
		});
		await mount(
			<>
				<MetadataPanel file={{...notes, favorite: false}} onClose={() => {}} />
				<Toaster />
			</>,
			{daemon}
		);
		await click(button('Add to favorites'));
		await waitForText('Failed to update favorite');
		expect(button('Add to favorites')).toBeTruthy();
		expect(daemon.callsTo('action:metadata.set_favorite.input')).toEqual([{entry_uuid: notes.id, is_favorite: true}]);
	}, 15_000);
});

const platform = {
	convertFileSrc: (path: string) => `asset://localhost${path}`,
	getMediaSrc: async (path: string) => `http://127.0.0.1:9420/media${path}`
} as Partial<Platform>;

let fetched: string[] = [];
let bodies: Record<string, string | Uint8Array> = {};
const realFetch = globalThis.fetch;
beforeEach(() => {
	fetched = [];
	bodies = {};
	globalThis.fetch = (async (input: RequestInfo | URL) => {
		const url = String(input);
		fetched.push(url);
		const key = Object.keys(bodies).find(suffix => url.endsWith(suffix));
		return key === undefined ? new Response('', {status: 404}) : new Response(bodies[key]);
	}) as typeof fetch;
});
afterEach(() => {
	cleanup();
	globalThis.fetch = realFetch;
});

const overlayOpen = () => (document.body.textContent ?? '').includes('ESC or Space to close');
const media = (tag: string) => [...document.body.querySelectorAll<HTMLMediaElement>(tag)];
const images = () => [...document.body.querySelectorAll<HTMLImageElement>('img')].map(image => image.getAttribute('src') ?? '');

/** Open the folder, select `file` and press Space. */
async function preview(file: File, files: File[] = [beach, notes, blob, clip, song, photos, remoteNotes], answers: Record<string, Answer> = {}) {
	const app = await mountApp({
		url: explorerUrl(folder),
		platform,
		answers: {
			'query:files.directory_listing': {files, total_count: files.length, has_more: false},
			'query:files.by_id': (input: unknown) => files.find(candidate => candidate.id === (input as {file_id: string}).file_id) ?? file,
			...answers
		}
	});
	const card = await waitFor(() => document.body.querySelector(`[data-file-id="${file.id}"]`), 'the file in the folder');
	await click(card.lastElementChild!);
	await press(document.body, ' ', {code: 'Space'});
	await waitFor(overlayOpen, 'the preview');
	await settle(6);
	return app;
}

describe('opening and closing', () => {
	test('the space bar opens the selected file and Escape closes it', async () => {
		await preview(notes);
		await press(document.body, 'Escape', {code: 'Escape'});
		await waitFor(() => !overlayOpen(), 'the preview to close');
	});

	test('the arrow keys move to the next and previous file of the folder', async () => {
		bodies['/notes.txt'] = 'first note';
		const app = await preview(beach, [beach, notes]);
		await press(document.body, 'ArrowRight', {code: 'ArrowRight'});
		await waitForText('first note');
		expect(app.text()).toContain('notes.txt');
		await press(document.body, 'ArrowLeft', {code: 'ArrowLeft'});
		await waitFor(() => !app.text().includes('first note'), 'the previous file');
	});
});

describe('what each kind shows', () => {
	test('an image shows its largest thumbnail first and then the original from disk', async () => {
		await preview(beach);
		await waitFor(() => images().some(src => src === 'asset://localhost/home/user/Documents/beach.jpg'), 'the original image');
		// detail@1x is 1024 pixels; grid@2x is 512 despite the larger scale factor.
		expect(images().some(src => src.includes('content-beach/thumb/detail@1x.webp'))).toBe(true);
	});

	test('a text file shows its content', async () => {
		bodies['/notes.txt'] = 'milk\nbread\ncoffee';
		const app = await preview(notes);
		await waitForText('bread');
		expect(app.text()).toContain('milk');
		expect(fetched.some(url => url === 'http://127.0.0.1:9420/media/home/user/Documents/notes.txt')).toBe(true);
	});

	test('a file of unknown kind is shown as text only when its bytes are text', async () => {
		bodies['/blob.bin'] = 'KEY=value\nMODE=fast';
		const text = await preview(blob);
		await waitForText('MODE=fast');
		expect(text.text()).toContain('KEY=value');
		// Read once to decide, and shown from those bytes.
		expect(fetched.filter(url => url.endsWith('/blob.bin'))).toHaveLength(1);
		cleanup();

		bodies['/blob.bin'] = new Uint8Array([0x7f, 0x45, 0x4c, 0x46, 0x00, 0x01, 0x02, 0x00]);
		const binary = await preview(blob);
		await settle(6);
		expect(binary.text()).not.toContain('ELF');
		expect(binary.text()).toContain('64 B');
	});

	test('video and audio play from the loopback stream, not the asset protocol', async () => {
		await preview(clip);
		await waitFor(() => media('video').some(video => video.src.includes('/media/home/user/Documents/clip.mp4')), 'the video source');
		cleanup();

		await preview(song);
		await waitFor(() => media('audio').some(audio => audio.src.includes('/media/home/user/Documents/song.mp3')), 'the audio source');
	});

	test('a folder lists what is inside it', async () => {
		const inside = fileFixture({name: 'sunset', extension: 'png', content_kind: 'image', wing_path: at('/home/user/Documents/Photos/sunset.png')});
		const app = await preview(photos, [photos, notes], {
			'query:files.directory_listing': (input: unknown) => {
				const path = (input as {path: WingPath}).path;
				const files = 'Physical' in path && path.Physical.path.endsWith('/Photos') ? [inside] : [photos, notes];
				return {files, total_count: files.length, has_more: false};
			}
		});
		await waitFor(() => app.text().includes('sunset'), 'the folder content');
	});
});

describe('a file on another device', () => {
	test('is not read from this machine, even when the same path exists here', async () => {
		bodies['/notes.txt'] = 'LOCAL SECRET that is a different file';
		const app = await preview(remoteNotes);
		await settle(8);
		expect(app.text()).not.toContain('LOCAL SECRET');
		expect(fetched.filter(url => url.includes('/media/'))).toEqual([]);
		expect(app.text()).toContain('server-notes');
	});

	test('an image there shows its synced thumbnail, without loading a local original', async () => {
		const remoteBeach = {...beach, id: 'remote-beach', is_local: false, wing_path: at('/home/user/Documents/beach.jpg', 'homelab')} as File;
		await preview(remoteBeach, [remoteBeach]);
		await settle(8);
		expect(images().some(src => src.includes('content-beach/thumb/detail@1x.webp'))).toBe(true);
		expect(images().some(src => src.startsWith('asset://'))).toBe(false);
	});
});

describe('the preview window', () => {
	const windowPlatform = (id: string, extra: Partial<Platform> = {}) =>
		fakePlatform({...platform, getCurrentWindowLabel: () => `quick-preview-${id}`, ...extra} as Partial<Platform>);

	test('loads the file named in the window label and closes on Escape', async () => {
		let closed = 0;
		bodies['/notes.txt'] = 'window text';
		const view = await mount(<QuickPreview />, {
			daemon: fakeDaemon({'query:files.by_id': notes}),
			platform: windowPlatform(notes.id, {closeCurrentWindow: () => void closed++} as Partial<Platform>)
		});
		await waitForText('window text');
		expect(view.text()).toContain('notes.txt');
		await press(window, 'Escape', {code: 'Escape'});
		expect(closed).toBe(1);
	});

	test('a file that cannot be loaded shows the reason instead of loading forever', async () => {
		const view = await mount(<QuickPreview />, {
			daemon: fakeDaemon({
				'query:files.by_id': () => {
					throw new Error('file was removed from the library');
				}
			}),
			platform: windowPlatform('missing')
		});
		await waitForText('file was removed from the library');
		expect(view.text()).not.toContain('Loading');
	});
});
