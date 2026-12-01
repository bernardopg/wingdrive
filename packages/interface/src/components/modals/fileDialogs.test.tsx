import {afterEach, describe, expect, mock, test} from 'bun:test';
import type {File} from '@wingdrive/ts-client';
import {
	allByRole,
	button,
	byText,
	cleanup,
	click,
	fakeDaemon,
	fileFixture,
	mount,
	openDialog,
	press,
	type,
	waitFor,
	waitForText,
	type Answer,
	type FakeDaemon
} from '../../__tests__/harness';
import {laptopPath} from '../../__tests__/explorerHarness';

const {Dialogs, Toaster, TooltipProvider} = await import('@wingdrive/primitives');
const {useDeleteConfirmationDialog} = await import('./DeleteConfirmationModal');
const {useBatchRenameDialog} = await import('./BatchRenameModal');

afterEach(cleanup);

let openDelete: ReturnType<typeof useDeleteConfirmationDialog>;
let openRename: ReturnType<typeof useBatchRenameDialog>;
function Openers() {
	openDelete = useDeleteConfirmationDialog();
	openRename = useBatchRenameDialog();
	return null;
}

async function shell(answers: Record<string, Answer> = {}): Promise<FakeDaemon> {
	const daemon = fakeDaemon(answers);
	await mount(
		<TooltipProvider>
			<Openers />
			<Dialogs />
			<Toaster />
		</TooltipProvider>,
		{daemon}
	);
	return daemon;
}

const named = (name: string, extension: string | null = 'jpg', overrides: Partial<File> = {}) =>
	fileFixture({name, extension, wing_path: laptopPath(`/home/user/Pictures/${name}${extension ? `.${extension}` : ''}`), ...overrides});
const plan = (last_copies: number | null, unknown_files: number | null) => ({
	files: 1,
	bytes: 1,
	conflicts: 0,
	items: [],
	truncated: false,
	last_copies,
	unknown_files
});
const text = () => document.body.textContent ?? '';

describe('delete confirmation', () => {
	test('one file is named, and confirming runs the delete and closes', async () => {
		await shell({'query:files.preflight': plan(0, 0)});
		const confirmed = mock(async () => {});
		const cancelled = mock(() => {});
		await openDialog(() => openDelete({files: [named('beach')], permanent: false, onConfirm: confirmed, onCancelled: cancelled}));
		expect(text()).toContain('Delete "beach.jpg"?');
		expect(text()).toContain('The file will be moved to trash.');

		await click(button('Delete'));
		await waitFor(() => !text().includes('Delete "beach.jpg"?'), 'the dialog to close');
		expect(confirmed).toHaveBeenCalledTimes(1);
		expect(cancelled).not.toHaveBeenCalled();
	});

	test('a folder and a selection get their own wording', async () => {
		await shell({'query:files.preflight': plan(0, 0)});
		await openDialog(() => openDelete({files: [named('Trips', null, {kind: 'Directory'})], permanent: false, onConfirm: () => {}}));
		expect(text()).toContain('The folder and all its contents will be moved to trash.');
		cleanup();

		await shell({'query:files.preflight': plan(0, 0)});
		await openDialog(() => openDelete({files: [named('a'), named('b'), named('c')], permanent: false, onConfirm: () => {}}));
		expect(text()).toContain('Delete 3 items?');
		expect(text()).toContain('All selected items will be moved to trash.');
	});

	test('a permanent delete warns that it cannot be undone and does not mention the trash', async () => {
		await shell({'query:files.preflight': plan(0, 0)});
		await openDialog(() => openDelete({files: [named('beach')], permanent: true, onConfirm: () => {}}));
		expect(text()).toContain('Permanently delete "beach.jpg"? This cannot be undone.');
		expect(text()).toContain('Permanent deletion cannot be undone.');
		expect(text()).not.toContain('moved to trash');
		expect(allByRole('button', 'Permanently delete')).toHaveLength(1);
	});

	test('cancelling, by button or by Escape, tells the caller exactly once', async () => {
		await shell({'query:files.preflight': plan(0, 0)});
		const cancelled = mock(() => {});
		await openDialog(() => openDelete({files: [named('beach')], permanent: false, onConfirm: () => {}, onCancelled: cancelled}));
		await click(button('Cancel'));
		await waitFor(() => !text().includes('Delete "beach.jpg"?'), 'the dialog to close');
		expect(cancelled).toHaveBeenCalledTimes(1);
		cleanup();

		await shell({'query:files.preflight': plan(0, 0)});
		const escaped = mock(() => {});
		await openDialog(() => openDelete({files: [named('beach')], permanent: false, onConfirm: () => {}, onCancelled: escaped}));
		await press(document.activeElement ?? document.body, 'Escape', {code: 'Escape'});
		await waitFor(() => escaped.mock.calls.length > 0, 'the cancel callback');
		expect(escaped).toHaveBeenCalledTimes(1);
	});

	test('says when the files are the last copy, or when copies are unknown', async () => {
		const daemon = await shell({'query:files.preflight': plan(2, 1)});
		const files = [named('a'), named('b'), named('c')];
		await openDialog(() => openDelete({files, permanent: false, onConfirm: () => {}}));
		await waitForText('2 files are the last copy of their content in this library.');
		expect(text()).toContain('1 file is not indexed with its content, so other copies are unknown.');
		expect(daemon.callsTo('query:files.preflight')).toEqual([
			{operation: 'Delete', sources: files.map(file => file.wing_path), destination: null, on_conflict: null}
		]);
	});

	test('says nothing about copies when every file has another one', async () => {
		await shell({'query:files.preflight': plan(0, 0)});
		await openDialog(() => openDelete({files: [named('beach')], permanent: false, onConfirm: () => {}}));
		expect(text()).not.toContain('last copy');
		expect(text()).not.toContain('unknown');
	});
});

describe('batch rename', () => {
	const files = () => [named('IMG_0001'), named('IMG_0002'), named('IMG_0003')];
	const inputs = () => [...document.body.querySelectorAll<HTMLInputElement>('input')];
	const submit = () => allByRole('button').filter(element => /^Rename/.test(element.textContent ?? '')).pop() as HTMLButtonElement;

	/** A daemon whose rename job completes, or fails for the names listed. */
	function renamer(failing: string[] = []) {
		let next = 0;
		const daemon: FakeDaemon = fakeDaemon({
			'action:files.rename.input': (input: unknown) => {
				const id = `job-${++next}`;
				const failed = failing.includes((input as {new_name: string}).new_name);
				setTimeout(
					() =>
						daemon.emit(
							failed
								? {JobFailed: {job_id: id, error: 'name is taken'}}
								: {JobCompleted: {job_id: id, output: {type: 'FileRename', data: {}}}}
						),
					0
				);
				return {id};
			}
		});
		return daemon;
	}

	async function open(daemon: FakeDaemon, list = files()) {
		await mount(
			<TooltipProvider>
				<Openers />
				<Dialogs />
				<Toaster />
			</TooltipProvider>,
			{daemon}
		);
		await openDialog(() => openRename(list));
		return list;
	}

	test('nothing can be applied until a rule changes a name', async () => {
		await open(renamer());
		expect(text()).toContain('Rename 3 items');
		expect(submit().disabled).toBe(true);
	});

	test('find and replace previews the new names and renames each file in order', async () => {
		const daemon = renamer();
		const list = await open(daemon);
		const [find, replace] = inputs();
		await type(find!, 'IMG_');
		await type(replace!, 'trip-');
		expect(text()).toContain('trip-0001.jpg');
		expect(submit().textContent).toBe('Rename 3');

		await click(submit());
		await waitFor(() => daemon.callsTo('action:files.rename.input').length === 3, 'the three renames');
		expect(daemon.callsTo('action:files.rename.input')).toEqual(
			list.map((file, index) => ({target: file.wing_path, new_name: `trip-000${index + 1}.jpg`}))
		);
		await waitForText('Renamed 3 items');
	});

	test('a numbered pattern pads the counter and starts where asked', async () => {
		const daemon = renamer();
		await open(daemon);
		const [, , template, start, digits] = inputs();
		await type(template!, 'day {n}');
		await type(start!, '9');
		await type(digits!, '3');
		for (const name of ['day 009.jpg', 'day 010.jpg', 'day 011.jpg']) expect(text()).toContain(name);
	});

	test('names that clash or are invalid block the rename and say why', async () => {
		await open(renamer());
		const template = inputs()[2]!;
		await type(template, 'same');
		expect(submit().disabled).toBe(true);
		expect(byText('same.jpg').getAttribute('title')).toBe('Duplicates another new name');

		await type(template, 'a/{n}');
		expect(byText('a/1.jpg').getAttribute('title')).toBe('Name contains a slash');

		await type(template, ' ');
		expect(byText('.jpg').getAttribute('title')).toBe('Name is empty');
		expect(submit().disabled).toBe(true);
	});

	test('a rename that fails is counted, and the others still run', async () => {
		const daemon = renamer(['trip-0002.jpg']);
		await open(daemon);
		const [find, replace] = inputs();
		await type(find!, 'IMG_');
		await type(replace!, 'trip-');
		await click(submit());
		await waitForText('1 of 3 renames failed');
		expect(daemon.callsTo('action:files.rename.input')).toHaveLength(3);
	});
});
