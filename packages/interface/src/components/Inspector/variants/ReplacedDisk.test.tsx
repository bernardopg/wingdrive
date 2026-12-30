import {afterEach, expect, test} from 'bun:test';
import {
	allByRole,
	cleanup,
	click,
	fakeDaemon,
	mount,
	waitFor,
	waitForText,
	type Answer
} from '../../../__tests__/harness';

const {Dialogs, Toaster, TooltipProvider} = await import('@wingdrive/primitives');
const {ReplacedDisk} = await import('./ReplacedDisk');

afterEach(cleanup);

const disk = {
	mount_point: '/home',
	old: {name: 'Home', total_capacity: 500 * 1024 ** 3},
	new: {name: 'home', total_capacity: 2 * 1024 ** 4},
	new_disk: 'fingerprint-2',
	locations: [
		{id: 'docs', name: 'Documents', path: '/home/ana/docs'},
		{id: 'photos', name: 'Photos', path: '/home/ana/photos'}
	],
	entry_count: 9
};
const text = () => document.body.textContent ?? '';
const button = (label: string) =>
	allByRole('button').find((element) => element.textContent === label) as HTMLButtonElement;

async function show(answers: Record<string, Answer>, is_available = false) {
	const daemon = fakeDaemon({'query:locations.replaced_disk': {replaced: disk}, ...answers});
	await mount(
		<TooltipProvider>
			<ReplacedDisk location={{id: 'docs', is_available}} />
			<Dialogs />
			<Toaster />
		</TooltipProvider>,
		{daemon}
	);
	return daemon;
}

async function compare() {
	await waitForText('Another disk is mounted at /home');
	await click(button('Compare the disks'));
}

test('a location that is there asks nothing and shows nothing', async () => {
	const daemon = await show({}, true);
	expect(text()).toBe('');
	expect(daemon.calls).toEqual([]);
});

test('a location whose disk is not connected offers no other disk', async () => {
	const daemon = await show({'query:locations.replaced_disk': {replaced: null}});
	await waitForText('Its disk is not connected');
	expect(daemon.callsTo('query:locations.replaced_disk')).toEqual([{location_id: 'docs'}]);
	expect(button('Compare the disks')).toBeUndefined();
});

test('the disks are compared in parts, and only the confirmation changes something', async () => {
	let release = () => {};
	const second = new Promise<void>((resolve) => (release = resolve));
	const missing = {path: '/home/ana/docs/a.txt', kind: 'missing', is_folder: false};
	const cut = {path: '/home/ana/docs/b.txt', kind: 'other_size', is_folder: false};
	const daemon = await show({
		'query:locations.compare_disk': async (input: unknown) => {
			if ((input as {after: number | null}).after === null) {
				return {entries: 6, same_files: 4, differences: [missing], next: 41};
			}
			await second;
			return {entries: 3, same_files: 1200, differences: [cut], next: null};
		},
		'action:locations.accept_disk.input': {locations: ['docs', 'photos'], jobs: ['j1', 'j2'], unscanned: []}
	});
	await compare();
	await waitForText('Compared 6 of 9…');
	for (const shown of ['Home', '500 GB', '2 TB', 'These 2 locations', 'Documents', 'Photos']) {
		expect(text()).toContain(shown);
	}
	// Half a comparison confirms nothing.
	expect(button('Use the new disk').disabled).toBe(true);

	release();
	await waitForText('1,204 files are the same.');
	expect(text()).toContain('2 items differ:');
	expect(text()).toContain('Missing/home/ana/docs/a.txt');
	expect(text()).toContain('Other size/home/ana/docs/b.txt');
	const asked = {locations: ['docs', 'photos'], new_disk: 'fingerprint-2'};
	expect(daemon.callsTo('query:locations.compare_disk')).toEqual([
		{...asked, after: null},
		{...asked, after: 41}
	]);
	expect(daemon.callsTo('action:locations.accept_disk.input')).toEqual([]);

	await click(button('Use the new disk'));
	await waitForText('The new disk was accepted');
	expect(daemon.callsTo('action:locations.accept_disk.input')).toEqual([asked]);
	await waitFor(() => !text().includes('1,204 files are the same.'));
});

test('a scan that did not start is named, and the disk is accepted all the same', async () => {
	await show({
		'query:locations.compare_disk': {entries: 9, same_files: 9, differences: [], next: null},
		'action:locations.accept_disk.input': {locations: ['docs', 'photos'], jobs: ['j1'], unscanned: ['photos']}
	});
	await compare();
	await waitForText('9 files are the same.');
	await click(button('Use the new disk'));
	await waitForText('but the scan of Photos did not start');
	expect(text()).not.toContain('Nothing was changed');
	await waitFor(() => !text().includes('9 files are the same.'));
});

test('a disk without any of the files says so, and a refusal keeps the dialog open', async () => {
	const differences = Array.from({length: 201}, (_, index) => ({
		path: `/home/ana/docs/${index}.txt`,
		kind: 'missing',
		is_folder: false
	}));
	await show({
		'query:locations.compare_disk': {entries: 201, same_files: 0, differences, next: null},
		'action:locations.accept_disk.input': () => {
			throw new Error('The disk at /home is not the one that was compared');
		}
	});
	await compare();
	await waitForText('The new disk has none of the indexed files');
	expect(text()).toContain('and 1 more');
	expect(text()).not.toContain('/200.txt');
	await click(button('Use the new disk'));
	await waitForText('Nothing was changed: Error: The disk at /home is not the one');
	expect(button('Use the new disk')).toBeDefined();
});

test('a comparison that fails cannot be confirmed, and a closed dialog asks no more', async () => {
	let answers = 0;
	const daemon = await show({
		'query:locations.compare_disk': () => {
			answers += 1;
			throw new Error('disk removed');
		}
	});
	await compare();
	await waitForText('Could not compare the disks: Error: disk removed');
	expect(button('Use the new disk').disabled).toBe(true);
	await click(button('Cancel'));
	await waitFor(() => !text().includes('Could not compare the disks'));
	expect(answers).toBe(1);
	expect(daemon.callsTo('action:locations.accept_disk.input')).toEqual([]);
});
