import {afterEach, expect, mock, test} from 'bun:test';
import {laptopPath, mountExplorer} from '../../__tests__/explorerHarness';
import {act, button, byRole, cleanup, click, fakeDaemon, fakePlatform, fileFixture, press, type, waitForText} from '../../__tests__/harness';
import {deviceFixture} from '../../__tests__/fixtures';
import type {FilePickerError, FilePickerRequest, FilePickerSelection, Platform} from '../../contexts/PlatformContext';

const {FilePickerBar} = await import('./FilePickerBar');
const folder = '/home/user/Documents';
const request: FilePickerRequest = {
	id: 'file-picker-1', mode: 'open', app_id: 'org.example.Editor', parent_window: '', title: 'Archive report',
	start_folder: folder, suggested_name: null,
	options: {
		accept_label: null, modal: true, multiple: false, directory: false, filters: [], current_filter: null,
		choices: [], current_folder: null, current_name: null, current_file: null, files: []
	}
};

afterEach(cleanup);

function picker(value: FilePickerRequest | null, platform: Partial<Platform> = {}) {
	return mountExplorer(<FilePickerBar />, {
		path: laptopPath(folder),
		daemon: fakeDaemon({'query:devices.list': [deviceFixture()]}),
		platform: fakePlatform({getFilePickerRequest: async () => value, ...platform})
	});
}

async function select(element: HTMLSelectElement, value: string) {
	await act(async () => {
		element.value = value;
		element.dispatchEvent(new Event('change', {bubbles: true}));
	});
}

test('sends the save name, filter, and choices, and waits for explicit overwrite approval', async () => {
	const respondFilePicker = mock(async (selection: FilePickerSelection) => {
		if (selection.kind === 'save' && !selection.overwrite) {
			throw {kind: 'exists', path: selection.path} satisfies FilePickerError;
		}
	});
	await picker({
		...request, mode: 'save', suggested_name: 'draft.txt',
		options: {
			...request.options,
			filters: [{name: 'Text', rules: [], globs: ['*.txt']}, {name: 'All', rules: [], globs: []}],
			choices: [
				{id: 'include-date', label: 'Include date', initial: 'false', options: []},
				{id: 'format', label: 'Format', initial: 'plain', options: [{id: 'plain', label: 'Plain'}, {id: 'rich', label: 'Rich'}]}
			]
		}
	}, {respondFilePicker});
	const bar = byRole('group', 'Archive report');
	const field = bar.querySelector<HTMLInputElement>('input[type=text]')!;
	expect(field.value).toBe('draft.txt');
	await type(field, 'archive.txt');
	await select(bar.querySelectorAll('select')[0]!, '1');
	await click(bar.querySelector('input[type=checkbox]')!);
	await select(bar.querySelectorAll('select')[1]!, 'rich');
	await press(field, 'Enter');
	await waitForText('already exists. Replace it?');
	const selection: FilePickerSelection = {
		kind: 'save', path: `${folder}/archive.txt`, overwrite: false,
		choices: [['include-date', 'true'], ['format', 'rich']], current_filter: 1
	};
	expect(respondFilePicker.mock.calls).toEqual([[selection]]);
	await click(button('Replace'));
	expect(respondFilePicker.mock.calls).toEqual([[selection], [{...selection, overwrite: true}]]);
}, 15_000);

test('opens a selected folder and returns only a selected local file', async () => {
	const respondFilePicker = mock(async (_selection: FilePickerSelection) => {});
	const child = fileFixture({name: 'Photos', kind: 'Directory', wing_path: laptopPath(`${folder}/Photos`)});
	const entry = fileFixture({name: 'cover', extension: 'jpg', wing_path: laptopPath(`${folder}/Photos/cover.jpg`)});
	const view = await picker(request, {respondFilePicker});
	await click(button('Open'));
	await waitForText('Select an item first.');

	await view.run(({selection}) => selection.setSelectedFiles([child]));
	await click(button('Open'));
	expect(view.handles().explorer.currentPath).toEqual(child.wing_path);
	expect(respondFilePicker).not.toHaveBeenCalled();
	await view.run(({selection}) => selection.setSelectedFiles([entry]));
	await click(button('Open'));
	expect(respondFilePicker).toHaveBeenCalledWith({
		kind: 'open', paths: [`${folder}/Photos/cover.jpg`], choices: [], current_filter: null
	});
}, 15_000);

test('lets the user close a picker whose request already ended', async () => {
	const closeCurrentWindow = mock(async () => {});
	await picker(null, {closeCurrentWindow});
	await waitForText('The app that asked for a file no longer waits for this window.');
	await click(button('Close'));
	expect(closeCurrentWindow).toHaveBeenCalledTimes(1);
}, 15_000);
