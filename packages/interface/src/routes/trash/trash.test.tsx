import {afterEach, expect, mock, test} from 'bun:test';
import type {TrashEntry} from '@wingdrive/ts-client';
import {allByRole, button, cleanup, click, fakeDaemon, fakePlatform, waitFor, waitForText} from '../../__tests__/harness';
import {mountExplorer} from '../../__tests__/explorerHarness';

const {TrashView} = await import('./index');

afterEach(cleanup);

const report: TrashEntry = {
	id: 'trash-1',
	name: 'report.pdf',
	original_path: '/home/user/Documents/report.pdf',
	deleted_at: Math.floor(Date.now() / 1000) - 3600,
	is_dir: false,
	size: 2048
};
const photos: TrashEntry = {
	id: 'trash-2',
	name: 'Photos',
	original_path: '/home/user/Photos',
	deleted_at: Math.floor(Date.now() / 1000) - 86400,
	is_dir: true,
	size: null
};

/** A trash whose list shrinks as items are restored or purged, like the real one. */
function trash(items: TrashEntry[], supported = true) {
	let current = items;
	const remove = (input: unknown) => {
		const ids = (input as {ids: string[]}).ids;
		current = current.filter(item => !ids.includes(item.id));
		return {};
	};
	return fakeDaemon({
		'query:jobs.list': {jobs: []},
		'query:trash.list': () => ({items: current, supported}),
		'action:trash.restore.input': remove,
		'action:trash.purge.input': remove
	});
}

const confirmWith = (answer: boolean) =>
	mock((_message: string, callback: (ok: boolean) => void) => callback(answer));

test('lists each item with where it was and its size, and none for a folder', async () => {
	const view = await mountExplorer(<TrashView />, {daemon: trash([report, photos])});
	await waitForText('report.pdf');
	const text = view.text();
	expect(text).toContain('/home/user/Documents');
	expect(text).toContain('2 KB');
	expect(text).toContain('/home/user');
	expect(text).toContain('—');
});

test('restore is disabled until something is selected, then restores the selection', async () => {
	const daemon = trash([report, photos]);
	const view = await mountExplorer(<TrashView />, {daemon});
	await waitForText('report.pdf');
	const restore = () => allByRole('button', 'Restore').find(element => element.textContent === 'Restore')!;
	expect((restore() as HTMLButtonElement).disabled).toBe(true);

	await click(button('Select report.pdf'));
	expect(button('Select report.pdf').getAttribute('aria-pressed')).toBe('true');
	expect((restore() as HTMLButtonElement).disabled).toBe(false);

	await click(restore());
	expect(daemon.callsTo('action:trash.restore.input')).toEqual([{ids: ['trash-1']}]);
	await waitFor(() => !view.text().includes('report.pdf'), 'the restored item to leave the list');
	expect(view.text()).toContain('Photos');
});

test('selecting twice clears the selection', async () => {
	await mountExplorer(<TrashView />, {daemon: trash([report])});
	await waitForText('report.pdf');
	await click(button('Select report.pdf'));
	await click(button('Select report.pdf'));
	expect(button('Select report.pdf').getAttribute('aria-pressed')).toBe('false');
});

test('emptying the trash asks first and deletes everything only on yes', async () => {
	const daemon = trash([report, photos]);
	const refuse = confirmWith(false);
	await mountExplorer(<TrashView />, {daemon, platform: fakePlatform({confirm: refuse})});
	await waitForText('report.pdf');
	await click(button('Empty Trash'));
	expect(refuse).toHaveBeenCalledTimes(1);
	expect(daemon.callsTo('action:trash.purge.input')).toEqual([]);
	cleanup();

	const accepted = trash([report, photos]);
	const second = await mountExplorer(<TrashView />, {daemon: accepted, platform: fakePlatform({confirm: confirmWith(true)})});
	await waitForText('report.pdf');
	await click(button('Empty Trash'));
	expect(accepted.callsTo('action:trash.purge.input')).toEqual([{ids: ['trash-1', 'trash-2']}]);
	await waitForText('The trash is empty.');
	expect(second.text()).not.toContain('report.pdf');
});

test('with a selection the button deletes only the selected items', async () => {
	const daemon = trash([report, photos]);
	const confirm = confirmWith(true);
	await mountExplorer(<TrashView />, {daemon, platform: fakePlatform({confirm})});
	await waitForText('report.pdf');
	await click(button('Select Photos'));
	await click(button('Delete Forever'));
	expect(daemon.callsTo('action:trash.purge.input')).toEqual([{ids: ['trash-2']}]);
});

test('one row can be restored or deleted on its own, naming the item in the question', async () => {
	const daemon = trash([report, photos]);
	const confirm = confirmWith(true);
	await mountExplorer(<TrashView />, {daemon, platform: fakePlatform({confirm})});
	await waitForText('report.pdf');
	const rowButtons = (name: string) =>
		[...button(`Select ${name}`).closest('li')!.querySelectorAll<HTMLElement>('button')].slice(1);

	await click(rowButtons('Photos')[1]!);
	expect(confirm.mock.calls[0]![0]).toContain('"Photos"');
	expect(daemon.callsTo('action:trash.purge.input')).toEqual([{ids: ['trash-2']}]);

	await click(rowButtons('report.pdf')[0]!);
	expect(daemon.callsTo('action:trash.restore.input')).toEqual([{ids: ['trash-1']}]);
});

test('says so when the system has no trash, and when the trash is empty', async () => {
	const unsupported = await mountExplorer(<TrashView />, {daemon: trash([], false)});
	await waitForText('does not let WingDrive read its trash');
	expect(unsupported.text()).not.toContain('The trash is empty.');
	cleanup();

	await mountExplorer(<TrashView />, {daemon: trash([])});
	await waitForText('The trash is empty.');
	expect((button('Empty Trash') as HTMLButtonElement).disabled).toBe(true);
});
