import {afterEach, expect, test} from 'bun:test';
import type {CompareEntry, CompareFoldersOutput, Event, JobOutput, WingPath} from '@wingdrive/ts-client';
import {button, byText, cleanup, click, fakeDaemon, mount, openDialog, waitForText, type FakeDaemon} from '../../__tests__/harness';

const {Dialogs, Toaster, TooltipProvider} = await import('@wingdrive/primitives');
const {useCompareFoldersDialog} = await import('./CompareFoldersModal');
const left = '/home/user/Photos';
const right = '/home/user/Backup';
const local = (path: string): WingPath => ({Physical: {device_slug: 'local', path}});
const side = (modified: number, is_dir = false): NonNullable<CompareEntry['left']> => ({is_dir, modified, size: is_dir ? 0 : 2048});
const changed: CompareEntry = {relative_path: 'albums/changed.jpg', status: 'Different', left: side(5), right: side(1)};
const onlyLeft: CompareEntry = {relative_path: 'albums/left.jpg', status: 'OnlyLeft', left: side(3), right: null};
const onlyRight: CompareEntry = {relative_path: 'albums/right.jpg', status: 'OnlyRight', left: null, right: side(3)};
const mismatch: CompareEntry = {relative_path: 'mismatch', status: 'Different', left: side(3), right: side(1, true)};
const copy = (copied: number, failed = 0, skipped = 0, errors: string[] = []): JobOutput => ({
	type: 'FileCopy', data: {copied_count: copied, failed_count: failed, skipped_count: skipped, total_bytes: copied * 2048, errors}
});
const deleted = (count: number, failed = 0): JobOutput => ({
	type: 'FileDelete', data: {deleted_count: count, failed_count: failed, total_bytes: count * 2048}
});

afterEach(cleanup);

/** A copy job that ends with JobFailed instead of an output. */
type FailedJob = {error: string};

function mockComparison(entries: CompareEntry[], jobs: {remove?: JobOutput; copy?: (JobOutput | FailedJob)[]} = {}) {
	let copies = 0;
	const report: CompareFoldersOutput = {entries, identical: 2, unreadable: 0};
	function complete(job_id: string, output: JobOutput | FailedJob) {
		const event: Event = 'error' in output
			? {JobFailed: {job_id, job_type: 'FileCopy', device_id: 'local', error: output.error}}
			: {JobCompleted: {job_id, output, job_type: output.type, device_id: 'local'}};
		daemon.emit(event);
		return {id: job_id};
	}
	const daemon = fakeDaemon({
		'query:files.compare_folders': report,
		'action:files.delete.input': () => complete('trash-old', jobs.remove ?? deleted(1)),
		'action:files.copy.input': () => {
			const index = copies++;
			return complete(`copy-${index}`, jobs.copy?.[index] ?? copy(1));
		}
	});
	return daemon;
}

async function compare(daemon: FakeDaemon) {
	let show: ReturnType<typeof useCompareFoldersDialog>;
	function Opener() {
		show = useCompareFoldersDialog();
		return null;
	}
	const view = await mount(<TooltipProvider><Opener /><Dialogs /><Toaster /></TooltipProvider>, {daemon});
	await openDialog(() => show(left, right));
	return view;
}

test('merges the selected differences in destination batches and trashes the older copy first', async () => {
	const daemon = mockComparison([changed, onlyLeft, onlyRight, mismatch], {copy: [copy(2), copy(1)]});
	await compare(daemon);
	await waitForText('4 differences');
	const checkbox = (name: string) => byText(name).closest('label')!.querySelector<HTMLInputElement>('input')!;
	expect(checkbox('mismatch').disabled).toBe(true);
	await click(checkbox('albums/right.jpg'));
	expect(checkbox('albums/right.jpg').checked).toBe(false);
	expect(button('Merge 2')).toBeTruthy();
	await click(checkbox('albums/right.jpg'));
	await click(button('Merge 3'));
	await waitForText('Merged 3 items');
	const writes = daemon.calls.filter(call => call.method.startsWith('action:files.'));
	expect(writes).toMatchObject([
		{method: 'action:files.delete.input', input: {
			targets: {paths: [local(`${right}/albums/changed.jpg`)]}, permanent: false, recursive: false
		}},
		{method: 'action:files.copy.input', input: {
			sources: {paths: [local(`${left}/albums/changed.jpg`), local(`${left}/albums/left.jpg`)]},
			destination: local(`${right}/albums`), overwrite: false, preserve_timestamps: true
		}},
		{method: 'action:files.copy.input', input: {
			sources: {paths: [local(`${right}/albums/right.jpg`)]}, destination: local(`${left}/albums`),
			overwrite: false, preserve_timestamps: true
		}}
	]);
}, 15_000);

test('reports items that the completed copy job failed or skipped', async () => {
	const daemon = mockComparison([onlyLeft, {...onlyLeft, relative_path: 'albums/second.jpg'}, {
		...onlyLeft, relative_path: 'albums/third.jpg'
	}], {copy: [copy(1, 1, 1, ['albums/second.jpg: Permission denied'])]});
	const view = await compare(daemon);
	await click(button('Merge 3'));
	await waitForText('2 items could not be merged');
	expect(view.text()).toContain('1 item failed to copy.');
	expect(view.text()).toContain('1 item was skipped because the destination already has an item with that name.');
	expect(view.text()).toContain('albums/second.jpg: Permission denied');
	expect(view.text()).not.toContain('Merged');
	expect(daemon.callsTo('action:files.copy.input')).toHaveLength(1);
}, 15_000);

test('counts every item of a copy job that failed outright and shows its error', async () => {
	const daemon = mockComparison([onlyLeft, onlyRight], {copy: [copy(1), {error: 'Destination is read-only'}]});
	const view = await compare(daemon);
	await click(button('Merge 2'));
	await waitForText('1 item could not be merged');
	expect(view.text()).toContain('1 item failed to copy.');
	expect(view.text()).toContain('Destination is read-only');
	expect(daemon.callsTo('action:files.copy.input')).toHaveLength(2);
}, 15_000);

test('stops before copying when the daemon cannot trash an older copy', async () => {
	const daemon = mockComparison([changed], {remove: deleted(0, 1)});
	const view = await compare(daemon);
	await click(button('Merge 1'));
	await waitForText('Merge stopped: 1 older copy could not be moved to the trash');
	expect(view.text()).not.toContain('Merged');
	expect(daemon.callsTo('action:files.copy.input')).toEqual([]);
}, 15_000);

test('an identical comparison offers no write operation', async () => {
	const daemon = mockComparison([]);
	await compare(daemon);
	await waitForText('The folders match (2 identical files).');
	expect((button('Merge') as HTMLButtonElement).disabled).toBe(true);
	expect(daemon.callsTo('query:files.compare_folders')).toEqual([{left, right}]);
}, 15_000);
