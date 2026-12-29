import {afterEach, beforeEach, describe, expect, test} from 'bun:test';
import {laptopPath, mountExplorer} from '../../../../__tests__/explorerHarness';
import type {File, MediaListingInput} from '@wingdrive/ts-client';
import {act, cleanup, fakeDaemon, fakeLayout, fileFixture, i18n, settle, waitFor} from '../../../../__tests__/harness';

const {MediaView} = await import('./MediaView');
const {formatDays} = await import('./utils');

const photo = (id: string, path: string, overrides: Partial<File> = {}) =>
	fileFixture({id, name: id, extension: 'jpg', content_kind: 'image', wing_path: laptopPath(path), ...overrides});
const photos = Array.from({length: 45}, (_, index) =>
	photo(`photo-${index}`, `/home/user/Documents/photo-${index}.jpg`)
);
const trip = Array.from({length: 60}, (_, index) =>
	photo(`trip-${index}`, `/home/user/Trip/trip-${index}.jpg`, {
		modified_at: new Date(Date.UTC(2026, 5, 30 - index, 12)).toISOString()
	})
);

let restoreLayouts: (() => void)[] = [];
beforeEach(() => {
	restoreLayouts = [fakeLayout(778)];
});
afterEach(() => {
	cleanup();
	for (const restore of restoreLayouts.reverse()) restore();
});

async function resizeTo(width: number) {
	restoreLayouts.push(fakeLayout(width));
	await act(async () => {
		window.dispatchEvent(new Event('resize'));
		await new Promise(requestAnimationFrame);
	});
	await settle(4);
}

const tile = (id: string) => document.querySelector<HTMLElement>(`[data-file-id="${id}"]`);
const cell = (index: number) => tile(`photo-${index}`)?.parentElement;

async function openMedia() {
	const daemon = fakeDaemon({
		'query:files.media_listing': (input: unknown) => {
			const {path} = input as MediaListingInput;
			const files = 'Physical' in path && path.Physical.path === '/home/user/Trip' ? trip : photos;
			return {files, total_count: files.length, has_more: false};
		}
	});
	const explorer = await mountExplorer(<MediaView />, {daemon});
	await waitFor(() => cell(44), 'the last photo');
	await settle(4);
	return {daemon, explorer};
}

const HEADER = 75;

/** Gives the gallery the scroll limits of a browser, which cuts `scrollTop` when the content gets short. */
function scrollable(viewHeight: number) {
	const gallery = cell(0)!.parentElement!;
	const scroller = gallery.parentElement!;
	const view = {height: viewHeight, scroller, scrollTo};
	let top = 0;
	const limit = () => Math.max(0, HEADER + parseFloat(gallery.style.height) - view.height);
	Object.defineProperties(scroller, {
		clientHeight: {configurable: true, get: () => view.height},
		scrollHeight: {configurable: true, get: () => limit() + view.height},
		scrollTop: {
			configurable: true,
			get: () => (top = Math.min(top, limit())),
			set: (value: number) => {
				top = Math.max(0, Math.min(value, limit()));
			}
		}
	});
	async function scrollTo(value: number) {
		scroller.scrollTop = value;
		await announce();
	}
	async function announce() {
		await act(async () => {
			scroller.dispatchEvent(new Event('scroll'));
		});
	}
	return Object.assign(view, {announce});
}

/** Checks each row against the size of its tiles and the height that can be scrolled. */
function expectRowsToFit() {
	const cells = photos.map((_, index) => cell(index)!);
	const tops = [...new Set(cells.map(({style}) => parseFloat(style.top)))];
	const size = parseFloat(cells[0]!.style.height);
	expect(tops).toEqual(tops.map((_, row) => row * (size + 1)));
	expect(parseFloat(cells[0]!.parentElement!.style.height)).toBe(tops.length * (size + 1));
	return {columns: Math.ceil(photos.length / tops.length), size};
}

test('rows follow the tile size when the width changes and the column count does not', async () => {
	await openMedia();
	const wide = expectRowsToFit();

	await resizeTo(500);
	const narrow = expectRowsToFit();
	expect(narrow.columns).toBe(4);

	await resizeTo(590);
	expect(expectRowsToFit()).toEqual({columns: 4, size: 146});

	await resizeTo(320);
	expect(expectRowsToFit()).toEqual({columns: 4, size: 79});

	await resizeTo(778);
	expect(expectRowsToFit()).toEqual(wide);
});

test('the same photos stay at the top after a resize that passes through a short gallery', async () => {
	await openMedia();
	const view = scrollable(634);
	// Half of the third row: photo-12 is the first photo in view.
	const start = HEADER + 2.5 * 129;
	await view.scrollTo(start);

	// The window gets tall and the view is briefly narrow, so the whole gallery fits without scrolling.
	view.height = 1194;
	await view.announce();
	await resizeTo(218);
	expect(view.scroller.scrollTop).toBe(0);
	await view.announce();

	await resizeTo(498);
	expectRowsToFit();
	expect(view.scroller.scrollTop).toBe(HEADER + 12 * 124 - 1194);
	await view.announce();

	view.height = 634;
	await resizeTo(499);
	expect(view.scroller.scrollTop).toBe(HEADER + 3.5 * 125);
	await view.announce();

	await resizeTo(778);
	expect(view.scroller.scrollTop).toBe(start);

	// A scroll after the resize replaces the kept position.
	await view.scrollTo(0);
	await resizeTo(498);
	expect(view.scroller.scrollTop).toBe(0);
});

test('the tiles fit beside a scrollbar that takes room', async () => {
	// Restored with the layout.
	Object.defineProperty(HTMLElement.prototype, 'clientWidth', {configurable: true, get: () => 768});
	await openMedia();
	const right = Math.max(
		...photos.map((_, index) => parseFloat(cell(index)!.style.left) + parseFloat(cell(index)!.style.width))
	);
	expect(right).toBeLessThanOrEqual(768);
	expect(right).toBeGreaterThan(760);
	// happy-dom has no layout. Without these classes some window heights never settle in a browser, a
	// horizontal scrollbar flashes while the window gets narrower, and the gallery runs under the status bar.
	expect(document.querySelector('.overflow-y-auto')!.className).toMatch(/^h-full overflow-x-hidden .*scrollbar-gutter:stable/);
});

test('days read as a range from the older one in each language', async () => {
	const spaced = (text: string) => text.replace(/\s/g, ' ');
	const [october, november, january] = [new Date(2025, 9, 15), new Date(2025, 10, 14), new Date(2026, 0, 2)];
	await i18n.changeLanguage('en');
	expect(spaced(formatDays(november, november))).toBe('November 14, 2025');
	expect(spaced(formatDays(november, october))).toBe('October 15 – November 14, 2025');
	expect(spaced(formatDays(november, january))).toBe('November 14, 2025 – January 2, 2026');
	await i18n.changeLanguage('pt');
	expect(spaced(formatDays(november, november))).toBe('14 de novembro de 2025');
	expect(spaced(formatDays(november, october))).toBe('15 de outubro – 14 de novembro de 2025');
	await i18n.changeLanguage('en');
});

describe('scroll position of a folder', () => {
	const openTrip = async ({explorer}: Awaited<ReturnType<typeof openMedia>>) => {
		await explorer.run((handles) => handles.explorer.navigateToPath(laptopPath('/home/user/Trip')));
		await waitFor(() => tile('trip-0'), 'the other folder');
		await settle(4);
	};
	const goTo = async (id: string, move: () => Promise<void>) => {
		await move();
		await waitFor(() => tile(id), id);
		await settle(4);
	};
	const scroller = () => document.querySelector('[data-file-id]')!.parentElement!.parentElement!.parentElement!;
	const scrollTo = async (top: number) => {
		await act(async () => {
			scroller().scrollTop = top;
			scroller().dispatchEvent(new Event('scroll'));
		});
		await settle(2);
	};

	test('a folder opens at the top, and going back or forward returns to the old place', async () => {
		const opened = await openMedia();
		const back = () => opened.explorer.run((handles) => handles.explorer.goBack());
		const forward = () => opened.explorer.run((handles) => handles.explorer.goForward());
		expect(scroller().scrollTop).toBe(0);
		await scrollTo(400);

		await openTrip(opened);
		expect(scroller().scrollTop).toBe(0);
		await scrollTo(250);

		await goTo('photo-0', back);
		expect(scroller().scrollTop).toBe(400);
		await goTo('trip-0', forward);
		expect(scroller().scrollTop).toBe(250);

		// Opening a folder again is a new visit, also when its files are still in the cache.
		await goTo('photo-0', () =>
			opened.explorer.run((handles) => handles.explorer.navigateToPath(laptopPath('/home/user/Documents')))
		);
		expect(scroller().scrollTop).toBe(0);
	});

	test('the position of the open folder is stored without leaving it', async () => {
		const opened = await openMedia();
		await scrollTo(400);
		await openTrip(opened);
		await scrollTo(250);
		// Closing the app ends no visit, so a restart only finds what is stored by now.
		await waitFor(() => Object.values(localStorage).some((value) => String(value).includes('"scrollTop":250')), 'the stored position');
		expect(scroller().scrollTop).toBe(250);
	});

	test('the date follows the scroll and the language of the interface', async () => {
		const opened = await openMedia();
		await openTrip(opened);
		const dates = () => document.querySelector('.sticky')!.textContent!.replace(/\s/g, ' ');
		// The newest photo is of June 30 and each one is a day older than the one before.
		expect(dates()).toMatch(/^\w+ \d+ – June 30, 2026$/);
		await act(async () => {
			await i18n.changeLanguage('pt');
		});
		expect(dates()).toMatch(/^\d+ de \w+ – 30 de junho de 2026$/);

		const first = dates();
		await scrollTo(HEADER + 6 * 129);
		expect(dates()).not.toBe(first);
		expect(dates()).not.toContain('30 de junho');
	});

	test('a change of width keeps the photos of the folder that is open', async () => {
		const opened = await openMedia();
		await scrollTo(HEADER + 5 * 129);
		await openTrip(opened);
		await scrollTo(HEADER + 2 * 129);

		// Six columns become four, so the row that starts with trip-12 moves from place 2 to 3.
		await resizeTo(499);
		expect(tile('trip-12')!.parentElement!.style.left).toBe('0px');
		expect(scroller().scrollTop).toBe(HEADER + 3 * 125);
	});
});

describe('live updates', () => {
	const shown = () => [...document.querySelectorAll('[data-file-id]')].map((element) => element.getAttribute('data-file-id'));
	const identified = (file: File, kind: File['content_kind']) =>
		({...file, content_kind: 'unknown', content_identity: {uuid: `content-${file.id}`, kind}}) as File;

	test('only a photo or a video of the open folder is added', async () => {
		const {daemon} = await openMedia();
		const send = async (...resources: File[]) => {
			await act(async () => {
				daemon.emit({ResourceChangedBatch: {resource_type: 'file', resources, metadata: null}});
			});
			await settle(2);
		};
		const before = shown();

		// A change also sends the folders above it, whose size changed.
		await send(
			fileFixture({id: 'log', name: 'server', extension: 'log', wing_path: laptopPath('/home/server.log')}),
			fileFixture({id: 'home', name: 'user', extension: null, kind: 'Directory', wing_path: laptopPath('/home/user')}),
			fileFixture({id: 'open', name: 'Documents', extension: null, kind: 'Directory', wing_path: laptopPath('/home/user/Documents')}),
			identified(photo('elsewhere', '/home/user/Trip/elsewhere.jpg'), 'image'),
			identified(photo('text', '/home/user/Documents/text.txt', {extension: 'txt'}), 'text'),
			// The daemon has not read this one yet, and its listing leaves it out until then.
			photo('unread', '/home/user/Documents/unread.jpg', {content_kind: 'unknown'})
		);
		expect(shown()).toEqual(before);

		await send(
			identified(photo('unread', '/home/user/Documents/unread.jpg'), 'image'),
			identified(photo('clip', '/home/user/Documents/2026/clip.mp4', {extension: 'mp4'}), 'video')
		);
		expect(shown()).toEqual([...before, 'unread', 'clip']);

		await send(identified(photo('photo-3', '/home/user/Documents/photo-3.jpg', {name: 'edited'}), 'image'));
		expect(shown()).toEqual([...before, 'unread', 'clip']);
		expect(tile('photo-3')!.textContent).toContain('edited.jpg');

		await send(identified(photo('unread', '/home/user/Trip/unread.jpg'), 'image'));
		expect(shown()).toEqual([...before, 'clip']);
	});
});
