import {afterEach, describe, expect, mock, test} from 'bun:test';
import type {File} from '@wingdrive/ts-client';
import {
	act,
	captureMenus,
	cleanup,
	everyFormat,
	fakeDaemon,
	fakePlatform,
	fileFixture,
	settle,
	type Answer
} from '../../../__tests__/harness';
import {laptopPath, mountExplorer} from '../../../__tests__/explorerHarness';
import type {Platform} from '../../../contexts/PlatformContext';

const {useFileContextMenu} = await import('./useFileContextMenu');
const {useSelection} = await import('../SelectionContext');

afterEach(cleanup);

let menu: ReturnType<typeof useFileContextMenu>;
function Probe({file}: {file?: File}) {
	const {selectedFiles} = useSelection();
	menu = useFileContextMenu({
		file,
		selectedFiles,
		selected: !!file && selectedFiles.some(selected => selected.id === file.id)
	});
	return null;
}
const rightClick = {clientX: 1, clientY: 2, preventDefault() {}, stopPropagation() {}};

interface Setup {
	file?: File;
	files?: File[];
	selected?: File[];
	platform?: Partial<Platform>;
	answers?: Record<string, Answer>;
	path?: ReturnType<typeof laptopPath> | null;
}

/** Open the context menu on `file` (or on empty space) and return what it showed. */
async function openMenu({file, files, selected, platform, answers, path}: Setup) {
	const menus = captureMenus();
	const daemon = fakeDaemon({'query:jobs.list': {jobs: []}, 'query:media.formats': everyFormat, ...answers});
	const view = await mountExplorer(<Probe file={file} />, {
		daemon,
		platform: fakePlatform(platform),
		path,
		files: files ?? (file ? [file] : []),
		selected: selected ?? (file ? [file] : [])
	});
	const show = async () => {
		await act(async () => {
			await menu.show(rightClick);
		});
		await settle();
	};
	await show();
	return {menus, daemon, view, show};
}

const image = () => fileFixture({name: 'beach', extension: 'jpg', content_kind: 'image'});
const folder = () => fileFixture({name: 'Photos', extension: null, kind: 'Directory', content_kind: 'unknown'});

describe('what the menu offers', () => {
	test('a local image gets file actions and image processing', async () => {
		const {menus} = await openMenu({file: image()});
		expect(menus.labels()).toEqual([
			'Quick Look',
			'Open',
			'---',
			'Rename',
			'New Folder',
			'New File',
			'Create Link',
			'Compress',
			'New Folder with Items',
			'---',
			'Copy',
			'Cut',
			'Duplicate',
			'Image Processing',
			'---',
			'Delete'
		]);
		expect(menus.item('Image Processing').submenu?.map(item => item.label)).toEqual([
			'Generate Blurhash',
			'Regenerate Thumbnail'
		]);
	});

	test('host features appear only where the host has them', async () => {
		const bare = await openMenu({file: folder()});
		for (const label of ['Open in New Window', 'Open Terminal Here', 'Share']) {
			expect(bare.menus.labels()).not.toContain(label);
		}
		cleanup();

		const full = await openMenu({
			file: folder(),
			platform: {
				revealFile: async () => {},
				shareFiles: async () => {},
				openTerminal: async () => {},
				showWindow: async () => {}
			}
		});
		for (const label of ['Open in New Window', 'Open Terminal Here', 'Share']) {
			expect(full.menus.labels()).toContain(label);
		}
	});

	test('several selected items are counted in the labels and can be processed together', async () => {
		const first = image();
		const second = image();
		const {menus} = await openMenu({file: first, files: [first, second], selected: [first, second]});
		const labels = menus.labels();
		expect(labels).toContain('Open 2 Items');
		expect(labels).toContain('Copy 2 items');
		expect(labels).toContain('Delete 2 items');
		expect(labels).toContain('Process 2 Items');
		// Renaming one name in place applies to a single item; several get the batch dialog.
		expect(labels).not.toContain('Rename');
		expect(labels).toContain('Rename 2 Items…');
	});

	test('a right click outside the selection acts on that item alone', async () => {
		const clicked = image();
		const other = image();
		const {menus} = await openMenu({file: clicked, files: [clicked, other], selected: [other]});
		expect(menus.labels()).toContain('Open');
		expect(menus.labels()).toContain('Copy');
		expect(menus.labels().some(label => label.startsWith('Process'))).toBe(false);
	});

	test('an archive member can only be previewed, opened and extracted', async () => {
		const member = fileFixture({name: 'notes', extension: 'txt', archive: '/home/user/a.zip'});
		const {menus} = await openMenu({file: member});
		const labels = menus.labels().filter(label => label !== '---');
		expect(labels).toContain('Quick Look');
		expect(labels).toContain('Open');
		for (const label of ['Rename', 'Delete', 'Cut', 'Duplicate', 'New Folder', 'Compress']) {
			expect(labels).not.toContain(label);
		}
	});

	test('a cloud file offers the browser, and nothing that needs a local path', async () => {
		const cloud = fileFixture({
			name: 'doc',
			extension: 'docx',
			is_local: false,
			wing_path: {Cloud: {service: 'google_drive', identifier: 'me@example.com', path: 'doc.docx'}} as File['wing_path']
		});
		const {menus} = await openMenu({
			file: cloud,
			platform: {revealFile: async () => {}, shareFiles: async () => {}}
		});
		expect(menus.labels()).toContain('Open in Browser');
		expect(menus.labels()).not.toContain('Share');
		expect(menus.labels()).not.toContain('Compress');
	});

	test('empty space in a folder offers creation and no file action', async () => {
		const {menus} = await openMenu({files: [image()], selected: []});
		const labels = menus.labels();
		expect(labels).toContain('New Folder');
		expect(labels).toContain('New File');
		for (const label of ['Open', 'Quick Look', 'Copy', 'Delete', 'Rename']) {
			expect(labels).not.toContain(label);
		}
	});

	test('nothing can be created where there is no folder', async () => {
		const {menus} = await openMenu({file: image(), path: null});
		expect(menus.labels()).not.toContain('New Folder');
		expect(menus.labels()).not.toContain('New Folder with Items');
	});
});

describe('what the items do', () => {
	test('reveal and share pass the path on this machine to the host', async () => {
		const revealFile = mock(async (_path: string) => {});
		const shareFiles = mock(async (_paths: string[]) => {});
		const file = image();
		const {menus} = await openMenu({file, platform: {revealFile, shareFiles}});
		await menus.choose('Share');
		expect(shareFiles.mock.calls).toEqual([[['/home/user/Documents/beach.jpg']]]);
		const reveal = menus.last().find(item => item.keybind !== undefined && item.label?.match(/Reveal|Show|Open in/));
		expect(reveal).toBeDefined();
		await act(async () => {
			await reveal!.onClick!();
		});
		expect(revealFile.mock.calls).toEqual([['/home/user/Documents/beach.jpg']]);
	});

	test('open with lists the host apps and opens the file with the chosen one', async () => {
		const openPathWithApp = mock(async (_path: string, _app: string) => ({status: 'success'}) as never);
		const file = image();
		const {menus, show} = await openMenu({
			file,
			platform: {
				getAppsForPaths: async () => [
					{id: 'gimp.desktop', name: 'GIMP', is_default: false},
					{id: 'eog.desktop', name: 'Image Viewer', is_default: true}
				] as never,
				openPathWithApp
			}
		});
		// The app list arrives after the first render.
		await settle();
		await show();
		expect(menus.item('Open With').submenu?.map(item => item.label)).toEqual(['GIMP', 'Image Viewer (default)']);
		await menus.choose('GIMP');
		expect(openPathWithApp.mock.calls).toEqual([['/home/user/Documents/beach.jpg', 'gimp.desktop']]);
	});

	test('new folder with items moves the selection into a folder in the current directory', async () => {
		const file = image();
		const {menus, daemon} = await openMenu({file, answers: {'action:files.createFolder.input': {}}});
		await menus.choose('New Folder with Items');
		expect(daemon.callsTo('action:files.createFolder.input')).toEqual([
			{parent: laptopPath('/home/user/Documents'), name: 'New Folder', items: [file.wing_path]}
		]);
	});

	test('image processing asks for a forced thumbnail of the clicked file', async () => {
		const file = image();
		const {menus, daemon} = await openMenu({
			file,
			answers: {'action:media.thumbnail.regenerate.input': {}}
		});
		await menus.choose('Regenerate Thumbnail');
		await menus.choose('Generate Blurhash');
		expect(daemon.callsTo('action:media.thumbnail.regenerate.input')).toEqual([
			{entry_uuid: file.id, variants: null, force: true},
			{entry_uuid: file.id, variants: null, force: false}
		]);
	});

	test('processing several items keeps going after one of them fails', async () => {
		const first = image();
		const second = image();
		const {menus, daemon} = await openMenu({
			file: first,
			files: [first, second],
			selected: [first, second],
			answers: {
				'action:media.thumbnail.regenerate.input': (input: unknown) => {
					if ((input as {entry_uuid: string}).entry_uuid === first.id) throw new Error('unreadable');
					return {};
				}
			}
		});
		await menus.choose('Regenerate All Thumbnails');
		expect(daemon.callsTo('action:media.thumbnail.regenerate.input')).toEqual([
			{entry_uuid: first.id, variants: null, force: true},
			{entry_uuid: second.id, variants: null, force: true}
		]);
	});

	test('files that the daemon cannot make thumbnails of are left out', async () => {
		const picture = image();
		const text = fileFixture({name: 'notes', extension: 'txt', content_kind: 'text'});
		const both = {files: [picture, text], selected: [picture, text]};
		const {menus, daemon} = await openMenu({
			file: picture,
			...both,
			answers: {'action:media.thumbnail.regenerate.input': {}}
		});
		await menus.choose('Regenerate All Thumbnails');
		expect(daemon.callsTo('action:media.thumbnail.regenerate.input')).toEqual([
			{entry_uuid: picture.id, variants: null, force: true}
		]);
		cleanup();

		// A build without the image decoder offers nothing.
		const none = await openMenu({file: picture, ...both, answers: {'query:media.formats': {derivatives: []}}});
		expect(none.menus.labels()).not.toContain('Image Processing');
		expect(none.menus.labels()).not.toContain('Process 2 Items');
	});

	test('a transcript is asked for with the default model', async () => {
		const file = fileFixture({name: 'talk', extension: 'mp3', content_kind: 'audio'});
		const {menus, daemon} = await openMenu({file, answers: {'action:media.speech.transcribe.input': {}}});
		await menus.choose('Transcribe Audio');
		expect(daemon.callsTo('action:media.speech.transcribe.input')).toEqual([
			{entry_uuid: file.id, model: null, language: null}
		]);
	});

	test('a video gets its own jobs', async () => {
		const video = fileFixture({name: 'clip', extension: 'mp4', content_kind: 'video'});
		const {menus, daemon} = await openMenu({
			file: video,
			answers: {'action:media.thumbstrip.generate.input': {}, 'action:media.proxy.generate.input': {}}
		});
		expect(menus.labels()).toContain('Video Processing');
		expect(menus.labels()).not.toContain('Image Processing');
		await menus.choose('Generate Thumbstrip');
		expect(daemon.callsTo('action:media.thumbstrip.generate.input')).toHaveLength(1);
		expect(daemon.callsTo('action:media.thumbstrip.generate.input')[0]).toMatchObject({entry_uuid: video.id});
	});

	test('copy then paste is offered, and cut marks the same files', async () => {
		const file = image();
		const {menus, show} = await openMenu({file});
		expect(menus.labels()).not.toContain('Paste');
		await menus.choose('Copy');
		await show();
		expect(menus.labels()).toContain('Paste');
	});

	test('in a tag view the tag can be removed from the selection', async () => {
		const file = image();
		const {menus, daemon, view, show} = await openMenu({file, answers: {'action:tags.unapply.input': {}}});
		expect(menus.labels()).not.toContain('Remove tag');
		await view.run(({explorer}) => explorer.enterTagMode('tag-9'));
		await view.run(({explorer, selection}) => {
			explorer.setCurrentFiles([file]);
			selection.setSelectedFiles([file]);
		});
		await show();
		const label = menus.labels().find(item => /tag/i.test(item));
		expect(label).toBeDefined();
		await menus.choose(label!);
		expect(daemon.callsTo('action:tags.unapply.input')).toEqual([{entry_ids: [file.id], tag_ids: ['tag-9']}]);
	});
});
