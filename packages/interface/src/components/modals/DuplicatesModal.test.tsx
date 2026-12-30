import {afterEach, expect, test} from 'bun:test';
import type {WingPath} from '@wingdrive/ts-client';
import {
	allByRole,
	cleanup,
	click,
	fakeDaemon,
	mount,
	openDialog,
	waitFor,
	waitForText,
	type FakeDaemon
} from '../../__tests__/harness';
import {laptopPath} from '../../__tests__/explorerHarness';

const {Dialogs, Toaster, TooltipProvider} = await import('@wingdrive/primitives');
const {useDuplicatesDialog} = await import('./DuplicatesModal');

afterEach(cleanup);

let openDuplicates: ReturnType<typeof useDuplicatesDialog>;
function Opener() {
	openDuplicates = useDuplicatesDialog();
	return null;
}

const folder = '/home/user/Pictures';
const original = laptopPath(`${folder}/a.jpg`);
const copy = laptopPath(`${folder}/backup/a copy.jpg`);
const second = laptopPath(`${folder}/old/a (2).jpg`);

type Ending = (job_id: string) => unknown;
const found = (groups: Array<{size: number; paths: WingPath[]}>): Ending => job_id => ({
	JobCompleted: {job_id, output: {type: 'DuplicateDetection', data: {groups}}}
});

/** A daemon whose scan job and delete job end the way the test says. */
async function scan(scanEnds: Ending, deleteEnds?: Ending): Promise<FakeDaemon> {
	const daemon: FakeDaemon = fakeDaemon({
		'query:jobs.info': {id: 'job', name: 'job', status: 'completed', progress: 1, created_at: ''},
		'action:files.duplicate_detection.input': () => {
			setTimeout(() => daemon.emit(scanEnds('scan-1')), 0);
			return {id: 'scan-1'};
		},
		'action:files.delete.input': () => {
			if (deleteEnds) setTimeout(() => daemon.emit(deleteEnds('delete-1')), 0);
			return {id: 'delete-1'};
		}
	});
	await mount(
		<TooltipProvider>
			<Opener />
			<Dialogs />
			<Toaster />
		</TooltipProvider>,
		{daemon}
	);
	await openDialog(() => openDuplicates(folder));
	return daemon;
}

const boxes = () => [...document.body.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')];
const submit = () => allByRole('button').find(element => /Trash/.test(element.textContent ?? '')) as HTMLButtonElement;
const text = () => document.body.textContent ?? '';

test('scans the folder by content and keeps the copy with the shortest path', async () => {
	const daemon = await scan(found([{size: 2048, paths: [copy, original, second]}]));
	await waitForText('3 copies · 2 KB each');
	expect(daemon.callsTo('action:files.duplicate_detection.input')).toEqual([
		{paths: [folder], algorithm: 'content_hash', threshold: 1}
	]);
	// Order as listed: the copy, the original, the second copy.
	expect(boxes().map(box => box.checked)).toEqual([true, false, true]);
	expect(text()).toContain('a.jpgkeep');
	expect(submit().textContent).toBe('Move 2 to Trash (4 KB)');
});

test('the marked copies go to the trash, never permanently', async () => {
	const daemon = await scan(
		found([{size: 2048, paths: [original, copy]}]),
		job_id => ({JobCompleted: {job_id, output: {type: 'FileDelete', data: {}}}})
	);
	await waitForText('2 copies');
	await click(submit());
	await waitFor(() => daemon.callsTo('action:files.delete.input').length === 1, 'the delete request');
	expect(daemon.callsTo('action:files.delete.input')).toEqual([
		{targets: {paths: [copy]}, permanent: false, recursive: false}
	]);
	await waitForText('Moved 1 duplicates to trash');
});

test('the last remaining copy of a set cannot be marked', async () => {
	await scan(found([{size: 1, paths: [original, copy]}]));
	await waitForText('2 copies');
	expect(boxes().map(box => box.checked)).toEqual([false, true]);
	await click(boxes()[0]!);
	expect(boxes().map(box => box.checked)).toEqual([false, true]);

	// Keeping the copy instead frees the original to be removed.
	await click(boxes()[1]!);
	await click(boxes()[0]!);
	expect(boxes().map(box => box.checked)).toEqual([true, false]);
});

test('nothing to do when no file repeats, and a failed scan gives its reason', async () => {
	await scan(found([]));
	await waitForText('No duplicates found.');
	expect(submit().disabled).toBe(true);
	cleanup();

	await scan(job_id => ({JobFailed: {job_id, error: 'permission denied: /home/user/Pictures/private'}}));
	await waitForText('permission denied: /home/user/Pictures/private');
	expect(submit().disabled).toBe(true);
});

test('a scan whose end was lost says so, instead of waiting for its result', async () => {
	await scan(() => 'Refresh');
	await waitForText('The scan ended, but its result did not arrive. Scan again.');
	expect(submit().disabled).toBe(true);
});

test('a delete that fails says why', async () => {
	await scan(found([{size: 1, paths: [original, copy]}]), job_id => ({JobFailed: {job_id, error: 'trash is full'}}));
	await waitForText('2 copies');
	await click(submit());
	await waitForText('Could not remove duplicates: trash is full');
});

test('a delete whose result was lost does not claim that the copies are gone', async () => {
	await scan(found([{size: 1, paths: [original, copy]}]), () => 'Refresh');
	await waitForText('2 copies');
	await click(submit());
	await waitForText('Could not remove duplicates: the result did not arrive. Check the files.');
	expect(text()).not.toContain('duplicates to trash');
});

test('a cancelled scan and a cancelled delete are named in words', async () => {
	await scan(job_id => ({JobCancelled: {job_id}}));
	await waitForText('The scan was cancelled.');
	expect(text()).not.toContain('Scan cancelled');
	cleanup();

	await scan(found([{size: 1, paths: [original, copy]}]), job_id => ({JobCancelled: {job_id}}));
	await waitForText('2 copies');
	await click(submit());
	await waitForText('Could not remove duplicates: the job was cancelled');
});
