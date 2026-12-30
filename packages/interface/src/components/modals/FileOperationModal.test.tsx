import {afterEach, describe, expect, mock, test} from 'bun:test';
import type {WingPath} from '@wingdrive/ts-client';
import {
	button,
	cleanup,
	click,
	fakeDaemon,
	fakePlatform,
	fileFixture,
	mount,
	openDialog,
	press,
	waitFor,
	waitForText,
	type Answer,
	type FakeDaemon
} from '../../__tests__/harness';
import {laptopPath} from '../../__tests__/explorerHarness';

const {Dialogs, Toaster, TooltipProvider} = await import('@wingdrive/primitives');
const {useFileOperationDialog} = await import('./FileOperationModal');

afterEach(cleanup);

let openOperation: ReturnType<typeof useFileOperationDialog>;
function Opener() {
	openOperation = useFileOperationDialog();
	return null;
}

const source = laptopPath('/home/user/Documents/report.pdf');
const backup = laptopPath('/home/user/Backup');
const formOpen = () => (document.body.textContent ?? '').includes('If files already exist:');

type JobEvent = (jobId: string) => unknown;
const completed: JobEvent = job_id => ({
	JobCompleted: {job_id, output: {type: 'FileCopy', data: {copied_count: 1, failed_count: 0, skipped_count: 0, errors: []}}}
});

/** A daemon that queues the copy as `job-1` and then reports how the job ended. */
function copier(ending: JobEvent | null = completed, extra: Record<string, Answer> = {}) {
	const daemon: FakeDaemon = fakeDaemon({
		'query:files.by_path': null,
		'query:files.preflight': {files: 1, bytes: 2048, conflicts: 0, items: [], truncated: false, last_copies: null, unknown_files: null},
		'query:devices.list': [],
		'action:files.copy.input': () => {
			if (ending) setTimeout(() => daemon.emit(ending('job-1')), 0);
			return {id: 'job-1'};
		},
		...extra
	});
	return daemon;
}

async function open(daemon: FakeDaemon, options: Partial<Parameters<typeof openOperation>[0]> = {}, platform = fakePlatform()) {
	await mount(
		<TooltipProvider>
			<Opener />
			<Dialogs />
			<Toaster />
		</TooltipProvider>,
		{daemon, platform}
	);
	await openDialog(() =>
		openOperation({operation: 'copy', sources: [source], destination: backup, ...options})
	);
}

const sent = (daemon: FakeDaemon) => daemon.callsTo('action:files.copy.input') as Array<Record<string, unknown>>;

describe('the form', () => {
	test('copies with safe defaults: skip what exists, keep timestamps, never overwrite', async () => {
		const done = mock(() => {});
		const daemon = copier();
		await open(daemon, {onComplete: done});
		expect(formOpen()).toBe(true);
		await click(button('Copy'));
		await waitFor(() => done.mock.calls.length === 1, 'the operation to finish');
		expect(sent(daemon)).toEqual([
			{
				sources: {paths: [source]},
				destination: backup,
				overwrite: false,
				verify_checksum: false,
				preserve_timestamps: true,
				move_files: false,
				copy_method: 'Auto',
				on_conflict: 'Skip'
			}
		]);
		await waitFor(() => !formOpen(), 'the dialog to close');
	});

	test('move and overwrite are sent as chosen', async () => {
		const daemon = copier();
		await open(daemon);
		await click(button(/^Move/));
		await click(document.body.querySelector<HTMLInputElement>('input[value="Overwrite"]')!);
		await click(button('Move'));
		await waitFor(() => sent(daemon).length === 1, 'the move request');
		expect(sent(daemon)[0]).toMatchObject({move_files: true, overwrite: true, on_conflict: 'Overwrite'});
	});

	test('the keyboard picks the mode and the conflict rule, and Enter starts', async () => {
		const daemon = copier();
		await open(daemon, {operation: 'move'});
		await press(window, '1', {ctrlKey: true});
		await press(window, 'k');
		await press(window, 'Enter');
		await waitFor(() => sent(daemon).length === 1, 'the copy request');
		expect(sent(daemon)[0]).toMatchObject({move_files: false, overwrite: false, on_conflict: 'AutoModifyName'});
	});

	test('cancel sends nothing', async () => {
		const daemon = copier();
		await open(daemon);
		await click(button('Close'));
		await waitFor(() => !formOpen(), 'the dialog to close');
		expect(sent(daemon)).toEqual([]);
	});

	test('copying a folder onto itself is dropped without asking', async () => {
		const daemon = copier();
		await open(daemon, {sources: [backup]});
		expect(formOpen()).toBe(false);
		expect(sent(daemon)).toEqual([]);
	});
});

describe('how it ends', () => {
	test('declining UAC shows cancellation in the dialog and allows another explicit retry', async () => {
		const done = mock(() => {});
		const daemon = copier(job_id => ({JobFailed: {job_id, error: 'Access denied (os error 5)'}}));
		const local = (path: string) => ({Physical: {device_slug: 'local', path}});
		await open(daemon, {
			sources: [local('/file')], destination: local('/protected'), onComplete: done
		}, fakePlatform({runAsAdmin: async () => ({status: 'cancelled'})}));
		await click(button('Copy'));
		await waitForText('Retry as administrator');
		await click(button('Retry as administrator'));
		await waitForText('Administrator action was cancelled');
		expect(button('Retry as administrator')).toBeTruthy();
		expect(done).not.toHaveBeenCalled();
	});

	test('a failed job stays open with the reason, and does not report completion', async () => {
		const done = mock(() => {});
		const daemon = copier(job_id => ({JobFailed: {job_id, error: 'disk full'}}));
		await open(daemon, {onComplete: done});
		await click(button('Copy'));
		await waitForText('disk full');
		expect(done).not.toHaveBeenCalled();
	});

	test('a job that copied some items and failed others lists what failed', async () => {
		const daemon = copier(job_id => ({
			JobCompleted: {
				job_id,
				output: {type: 'FileCopy', data: {copied_count: 2, failed_count: 1, skipped_count: 0, errors: ['locked.db: permission denied']}}
			}
		}));
		await open(daemon, {sources: [source, laptopPath('/home/user/a.txt'), laptopPath('/home/user/locked.db')]});
		await click(button('Copy'));
		await waitForText('locked.db: permission denied');
	});

	test('a move whose result was lost asks to check the files, and keeps the cut on the clipboard', async () => {
		const done = mock(() => {});
		const daemon = copier(() => 'Refresh', {
			'query:jobs.info': {id: 'job-1', name: 'file_copy', status: 'completed', progress: 1, created_at: ''}
		});
		await open(daemon, {operation: 'move', onComplete: done});
		await click(button('Move'));
		await waitForText('The move ended, but its result did not arrive.');
		expect(document.body.textContent).toContain('Result Unknown');
		// The clipboard drops a cut when the dialog reports completion.
		expect(done).not.toHaveBeenCalled();
	});

	test('a refusal to queue the job is shown as an error', async () => {
		const daemon = copier(null, {
			'action:files.copy.input': () => {
				throw new Error('destination is read-only');
			}
		});
		await open(daemon);
		await click(button('Copy'));
		await waitForText('destination is read-only');
		// One way out: the dialog used to show two "Close" buttons.
		expect(Array.from(document.querySelectorAll('button')).filter(b => b.textContent === 'Close')).toHaveLength(1);
	});
});

describe('paste that only asks on a name clash', () => {
	const listing = (paths: WingPath[]) => ({
		files: paths.map(path => fileFixture({wing_path: path})),
		total_count: paths.length,
		has_more: false
	});

	test('runs at once when no name in the destination matches', async () => {
		const done = mock(() => {});
		const daemon = copier(completed, {'query:files.directory_listing': listing([laptopPath('/home/user/Backup/other.txt')])});
		await open(daemon, {confirmOnlyOnConflict: true, onComplete: done});
		await waitFor(() => done.mock.calls.length === 1, 'the paste to finish by itself');
		expect(sent(daemon)).toHaveLength(1);
		expect(sent(daemon)[0]).toMatchObject({on_conflict: 'Skip', overwrite: false});
	});

	test('a copy pasted into its own folder keeps both without asking', async () => {
		const done = mock(() => {});
		const daemon = copier(completed, {'query:files.directory_listing': listing([source])});
		await open(daemon, {confirmOnlyOnConflict: true, destination: laptopPath('/home/user/Documents/'), onComplete: done});
		await waitFor(() => done.mock.calls.length === 1, 'the paste to finish by itself');
		expect(sent(daemon)[0]).toMatchObject({on_conflict: 'AutoModifyName', overwrite: false, move_files: false});
	});

	test('a Windows copy from the system clipboard into its own folder keeps both', async () => {
		const folder = laptopPath('C:\\Users\\wing\\Docs');
		const file: WingPath = {Physical: {device_slug: 'local', path: 'C:\\Users\\wing\\Docs\\d2.pdf'}};
		const daemon = copier(completed, {'query:files.directory_listing': listing([laptopPath('C:\\Users\\wing\\Docs\\d2.pdf')])});
		await open(daemon, {confirmOnlyOnConflict: true, sources: [file], destination: folder});
		await waitFor(() => sent(daemon).length === 1, 'the paste to start by itself');
		expect(sent(daemon)[0]).toMatchObject({on_conflict: 'AutoModifyName'});
	});

	test('a move into its own folder still asks', async () => {
		const daemon = copier(completed, {'query:files.directory_listing': listing([source])});
		await open(daemon, {confirmOnlyOnConflict: true, operation: 'move', destination: laptopPath('/home/user/Documents')});
		await waitFor(formOpen, 'the form');
		expect(sent(daemon)).toEqual([]);
	});

	test('waits for a decision when the name already exists there', async () => {
		const daemon = copier(completed, {'query:files.directory_listing': listing([laptopPath('/home/user/Backup/report.pdf')])});
		await open(daemon, {confirmOnlyOnConflict: true});
		await waitFor(() => daemon.callsTo('query:files.directory_listing').length > 0, 'the destination listing');
		await waitFor(formOpen, 'the form');
		expect(sent(daemon)).toEqual([]);
	});
});

test('a drop rechecks the source once even when Enter repeats', async () => {
	const daemon = copier();
	let release!: () => void;
	const validateDrop = mock(() => new Promise<void>(resolve => {release = resolve;}));
	const onSettled = mock(() => {});
	await open(daemon, {validateDrop, onSettled});
	await press(window, 'Enter');
	await press(window, 'Enter');
	expect(validateDrop).toHaveBeenCalledTimes(1);
	expect(sent(daemon)).toHaveLength(0);
	release();
	await waitFor(() => onSettled.mock.calls.length === 1, 'drop to settle');
	expect(sent(daemon)).toHaveLength(1);
	expect(sent(daemon)[0]).toMatchObject({verify_checksum: true, overwrite: false});
});

test('closing a drop preview while permission is checked never queues the move', async () => {
	const daemon = copier();
	let release!: () => void;
	const onSettled = mock(() => {});
	await open(daemon, {operation: 'move', validateDrop: () => new Promise<void>(resolve => {release = resolve;}), onSettled});
	await press(window, 'Enter');
	await click(button('Close'));
	release();
	await waitFor(() => onSettled.mock.calls.length === 1, 'validation to return');
	expect(sent(daemon)).toHaveLength(0);
});
