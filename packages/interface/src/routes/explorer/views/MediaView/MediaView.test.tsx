import {afterEach, beforeEach, expect, test} from 'bun:test';
import {laptopPath, mountExplorer} from '../../../../__tests__/explorerHarness';
import {act, cleanup, fakeDaemon, fakeLayout, fileFixture, settle, waitFor} from '../../../../__tests__/harness';

const {MediaView} = await import('./MediaView');

const photos = Array.from({length: 45}, (_, index) =>
	fileFixture({
		id: `photo-${index}`,
		name: `photo-${index}`,
		extension: 'jpg',
		content_kind: 'image',
		wing_path: laptopPath(`/home/user/Documents/photo-${index}.jpg`)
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

const cell = (index: number) => document.querySelector<HTMLElement>(`[data-file-id="photo-${index}"]`)?.parentElement;

async function openMedia() {
	await mountExplorer(<MediaView />, {
		daemon: fakeDaemon({
			'query:files.media_listing': {files: photos, total_count: photos.length, has_more: false}
		})
	});
	await waitFor(() => cell(44), 'the last photo');
	await settle(4);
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
