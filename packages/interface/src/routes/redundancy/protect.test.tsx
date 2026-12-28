import {afterEach, describe, expect, test} from 'bun:test';
import type {
	ProtectInput,
	ProtectPreviewInput,
	ProtectPreviewOutput,
	ProtectRun,
	ProtectTarget
} from '@wingdrive/ts-client';
import {mountApp} from '../../__tests__/appHarness';
import {allByRole, button, byText, cleanup, click, fileFixture, press, waitFor, waitForText} from '../../__tests__/harness';
import {deriveTitleFromPath} from '../../components/TabManager/deriveTitle';
import {getJobDisplayName, type JobListItem} from '../../components/JobManager/types';
import {MAX_FILES_IN_ADDRESS, protectLink, protectSelection} from './status';

afterEach(cleanup);

const target = (overrides: Partial<ProtectTarget>): ProtectTarget => ({
	location_id: 'location-backup',
	name: 'Backup',
	path: '/mnt/backup',
	volume_name: 'USB disk',
	available_bytes: 10 * 1024 ** 3,
	problem: null,
	...overrides
});

const targets = {
	targets: [
		target({}),
		target({location_id: 'location-photos', name: 'Photos', path: '/home/sam/Photos', problem: 'SameDisk'}),
		target({location_id: 'location-nas', name: 'Archive', path: '/mnt/nas', available_bytes: null, problem: 'DiskUnknown'})
	]
};

const preview = (overrides: Partial<ProtectPreviewOutput> = {}): ProtectPreviewOutput => ({
	plan: 'plan-1',
	can_start: true,
	problem: null,
	target: '/mnt/backup',
	file_count: 1500,
	total_bytes: 3 * 1024 ** 3,
	covered_count: 1,
	left_out_count: 0,
	available_bytes: 10 * 1024 ** 3,
	reserve_bytes: 256 * 1024 ** 2,
	files: [
		{
			file_id: 'file-1',
			source: '/home/sam/Photos/beach.jpg',
			destination: '/mnt/backup/Photos/beach.jpg',
			is_name_taken: true,
			size: 2048
		}
	],
	blocked: [
		{
			problem: 'SourceOffline',
			file_count: 2,
			total_bytes: 4096,
			files: [{file_id: 'file-2', path: '/mnt/old/a.txt', size: 2048}]
		}
	],
	...overrides
});

const protectRun = (overrides: Partial<ProtectRun>): ProtectRun => ({
	run_id: 'run-1',
	job_id: 'job-1',
	job_status: 'running',
	target: '/mnt/backup',
	created_at: '2026-12-28T10:00:00Z',
	finished_at: null,
	file_count: 4,
	total_bytes: 4096,
	protected_count: 1,
	protected_bytes: 1024,
	waiting_count: 3,
	failed_count: 0,
	retried_count: 0,
	failures: [],
	...overrides
});

const searchResult = () => ({
	files: [fileFixture({id: 'file-7', name: 'thesis'})],
	results: [],
	total_found: 1,
	search_id: 'search-1',
	facets: {},
	suggestions: [],
	pagination: {current_page: 1, total_pages: 1, has_next: false, has_previous: false, limit: 100, offset: 0},
	execution_time_ms: 1,
	index_type: 'Persistent',
	available_filters: []
});

const radios = () => [...document.querySelectorAll<HTMLInputElement>('input[type=radio]')];
const previews = (app: Awaited<ReturnType<typeof mountApp>>) =>
	app.daemon.callsTo('query:redundancy.protect_preview') as ProtectPreviewInput[];

describe('second copies', () => {
	test('an address names one selection', () => {
		const params = (link: {to: string}) => new URL(link.to, 'http://app').searchParams;
		const read = (link: {to: string; state?: unknown}) => protectSelection(params(link), link.state);
		expect(protectLink({}).to).toBe('/redundancy/protect');
		expect(read(protectLink({}))).toBe('AtRisk');
		expect(read(protectLink({volume: 'v'}))).toEqual({Volume: 'v'});
		expect(read(protectLink({volume: 'v', files: []}))).toEqual({Volume: 'v'});
		expect(read(protectLink({volume: 'v', files: ['a', 'b']}))).toEqual({Files: ['a', 'b']});
		const retry = protectLink({run: 'r', files: ['a'], target: '/mnt/a b'});
		expect(read(retry)).toEqual({Run: 'r'});
		expect(params(retry).get('to')).toBe('/mnt/a b');
		expect(deriveTitleFromPath('/redundancy/protect', '')).toBe('Second Copies');
		expect(getJobDisplayName({name: 'redundancy_protect'} as JobListItem)).toBe('Copying to another disk');
	});

	test('a long selection stays out of the address and never becomes every file', () => {
		const files = Array.from({length: 5000}, () => crypto.randomUUID());
		const link = protectLink({volume: 'v', files});
		expect(link.to).toBe('/redundancy/protect?selected=5000');
		const params = new URL(link.to, 'http://app').searchParams;
		expect(protectSelection(params, link.state)).toEqual({Files: files});
		// A restarted app has the address of the tab and nothing else.
		expect(protectSelection(params, null)).toBeNull();
		expect(protectSelection(params, {files: []})).toBeNull();

		const short = protectLink({files: files.slice(0, MAX_FILES_IN_ADDRESS)});
		expect(short.state).toBeUndefined();
		expect(short.to.length).toBeLessThan(1000);
	});

	test('a tab that lost its selection says so and asks for nothing', async () => {
		const app = await mountApp({
			url: '/redundancy/protect?selected=1200&to=%2Fmnt%2Fbackup',
			answers: {'query:redundancy.protect_runs': {runs: []}, 'query:search.files': searchResult()}
		});
		await waitForText('The selection of 1,200 files is gone.');
		expect(app.daemon.callsTo('query:redundancy.protect_targets')).toEqual([]);
		expect(previews(app)).toEqual([]);
		expect(allByRole('button', /^Make/)).toEqual([]);
		await click(button('View At-Risk Files'));
		await waitFor(() => app.url() === '/redundancy/at-risk?status=AtRisk', 'the list');
	});

	test('copies start only from the preview that was shown', async () => {
		const app = await mountApp({
			url: '/redundancy/protect?volume=volume-root',
			answers: {
				'query:redundancy.protect_targets': targets,
				'query:redundancy.protect_preview': preview(),
				'query:redundancy.protect_runs': {runs: []},
				'action:redundancy.protect.input': {run_id: 'run-1', job_id: 'job-1', file_count: 1500, total_bytes: 1}
			}
		});
		await waitForText('Where the copies go');
		expect(radios().map(radio => radio.disabled)).toEqual([false, true, true]);
		expect(app.text()).toContain('The files are already on this physical disk.');
		expect(app.text()).toContain('An unknown disk never counts as another disk.');
		expect(app.text()).toContain('USB disk10.0 GB free');
		// No folder is chosen for the person, so there is nothing to preview or to start.
		expect(previews(app)).toEqual([]);
		expect(app.text()).not.toContain('Make ');

		await click(radios()[0]!);
		await waitForText('1,500 copies to make, 3.0 GB');
		expect(previews(app)).toEqual([{selection: {Volume: 'volume-root'}, target: '/mnt/backup', limit: 100}]);
		for (const text of [
			'1 more file has the same content',
			'256.0 MB of it stay free',
			'/mnt/backup/Photos/beach.jpg',
			'This name is taken.',
			'and 1,499 more files',
			'2 files (4.0 KB) will not be copied: the disk of the file is disconnected',
			'/mnt/old/a.txt',
			'and 1 more file'
		]) {
			expect(app.text()).toContain(text);
		}

		await click(button('Make 1,500 copies'));
		await waitFor(() => app.daemon.callsTo('action:redundancy.protect.input').length > 0, 'the start');
		const started = app.daemon.callsTo('action:redundancy.protect.input')[0] as ProtectInput;
		expect(started).toEqual({selection: {Volume: 'volume-root'}, target: '/mnt/backup', plan: 'plan-1'});
		// A second click must not start the same files again.
		await waitFor(() => allByRole('button', /^Make/).length === 0, 'the preview to go');
		expect(radios().some(radio => radio.checked)).toBe(false);
	});

	test('a plan that is out of date shows the reason and a new preview', async () => {
		let plan = 1;
		const app = await mountApp({
			url: '/redundancy/protect?to=%2Fmnt%2Fbackup',
			answers: {
				'query:redundancy.protect_targets': targets,
				'query:redundancy.protect_preview': () => preview({plan: `plan-${plan}`, file_count: plan}),
				'query:redundancy.protect_runs': {runs: []},
				'action:redundancy.protect.input': () => {
					plan = 2;
					throw new Error('the files changed since the preview');
				}
			}
		});
		await waitForText('1 copy to make');
		expect(radios()[0]!.checked).toBe(true);
		await waitFor(() => !button('Make 1 copy').hasAttribute('disabled'), 'the start button');
		await click(button('Make 1 copy'));
		await waitForText('Nothing was started: ');
		expect(app.text()).toContain('the files changed since the preview');
		await waitForText('2 copies to make');
	});

	test('a target without room or without a use cannot start', async () => {
		const app = await mountApp({
			url: '/redundancy/protect?to=%2Fmnt%2Fbackup',
			answers: {
				'query:redundancy.protect_targets': {targets: [target({problem: 'Offline'})]},
				'query:redundancy.protect_preview': preview({can_start: false, problem: 'NoSpace', left_out_count: 3}),
				'query:redundancy.protect_runs': {runs: []}
			}
		});
		await waitForText('There is not enough free space for the copies and the reserve.');
		expect(app.text()).toContain('3 files are over the limit of one run');
		expect(app.text()).toContain('No folder of this device can receive the copies.');
		expect(button('Make 1,500 copies').hasAttribute('disabled')).toBe(true);
	});

	test('a run can be paused, resumed and cancelled', async () => {
		let status: ProtectRun['job_status'] = 'running';
		const control = (next: ProtectRun['job_status']) => () => {
			status = next;
			return {success: true};
		};
		const app = await mountApp({
			url: '/redundancy/protect',
			answers: {
				'query:redundancy.protect_targets': targets,
				'query:redundancy.protect_runs': () => ({runs: [protectRun({job_status: status})]}),
				'action:jobs.pause.input': control('paused'),
				'action:jobs.resume.input': control('running'),
				'action:jobs.cancel.input': control(null)
			}
		});
		await waitForText('1 of 4 files protected (1.0 KB)');
		expect(app.text()).toContain('Copying');
		await click(button('Pause'));
		await waitForText('Paused');
		expect(app.daemon.callsTo('action:jobs.pause.input')).toEqual([{job_id: 'job-1'}]);
		await click(button('Resume'));
		await waitFor(() => allByRole('button', 'Pause').length > 0, 'the running job');
		await click(button('Cancel'));
		await waitForText('Stopped');
		expect(app.text()).toContain('3 files were not copied');
		expect(allByRole('button', 'Pause')).toEqual([]);
	});

	test('a file that stays at risk says why, and the retry previews it again', async () => {
		const app = await mountApp({
			url: '/redundancy/protect',
			answers: {
				'query:redundancy.protect_targets': targets,
				'query:redundancy.protect_preview': preview({file_count: 1}),
				'query:redundancy.protect_runs': {
					runs: [
						protectRun({
							job_status: 'completed',
							waiting_count: 0,
							protected_count: 1,
							failed_count: 2,
							retried_count: 1,
							failures: [
								{
									file_id: 'file-1',
									path: '/home/sam/Photos/beach.jpg',
									size: 2048,
									problem: 'VerificationFailed',
									detail: 'one bad byte'
								}
							]
						})
					]
				}
			}
		});
		await waitForText('2 files are still at risk');
		for (const text of [
			'/home/sam/Photos/beach.jpg',
			'the copy did not match the file and was deleted',
			'1 file moved to a later run',
			'and 1 more file',
			'Finished'
		]) {
			expect(app.text()).toContain(text);
		}
		await click(button('Try again'));
		await waitForText('1 copy to make');
		expect(app.url()).toBe('/redundancy/protect?run=run-1&to=%2Fmnt%2Fbackup');
		expect(previews(app).at(-1)).toEqual({selection: {Run: 'run-1'}, target: '/mnt/backup', limit: 100});
	});

	test('the at-risk list hands over its volume', async () => {
		const app = await mountApp({
			url: '/redundancy/at-risk?status=AtRisk&volume=volume-root',
			answers: {
				'query:search.files': searchResult(),
				'query:redundancy.protect_targets': targets,
				'query:redundancy.protect_runs': {runs: []}
			}
		});
		await waitForText('thesis');
		await click(button('Copy to another disk'));
		await waitFor(() => app.url() === '/redundancy/protect?volume=volume-root', 'the volume');
		expect(app.daemon.callsTo('query:redundancy.protect_targets')).toEqual([{selection: {Volume: 'volume-root'}}]);
		await click(button('Back to Redundancy'));
		await waitFor(() => app.url() === '/redundancy', 'the dashboard');
	});

	test('selected files go alone, and the other lists offer no copy', async () => {
		const app = await mountApp({
			url: '/redundancy/at-risk?status=AtRisk&volume=volume-root',
			answers: {'query:search.files': searchResult(), 'query:redundancy.protect_targets': targets, 'query:redundancy.protect_runs': {runs: []}}
		});
		await waitForText('thesis');
		await click(byText(/^thesis/));
		await click(button('Copy 1 selected file to another disk'));
		await waitFor(() => app.url() === '/redundancy/protect?files=file-7', 'the selected file');
		expect(app.daemon.callsTo('query:redundancy.protect_targets')).toEqual([{selection: {Files: ['file-7']}}]);
		app.unmount();

		await mountApp({
			url: '/redundancy/at-risk?status=Redundant',
			answers: {'query:search.files': searchResult()}
		});
		await waitForText('thesis');
		expect(allByRole('button', /another disk/)).toEqual([]);
	});

	test('many selected files reach the page without the address', async () => {
		const files = Array.from({length: MAX_FILES_IN_ADDRESS + 1}, (_, i) => fileFixture({id: `file-${i}`, name: `photo ${i}`}));
		const app = await mountApp({
			url: '/redundancy/at-risk?status=AtRisk',
			answers: {
				'query:search.files': {...searchResult(), files, total_found: files.length},
				'query:redundancy.protect_targets': targets,
				'query:redundancy.protect_runs': {runs: []}
			}
		});
		await waitForText('photo 0');
		await click(byText(/^photo 0/));
		await press(document, 'a', {ctrlKey: true});
		await click(button(`Copy ${files.length} selected files to another disk`));
		await waitFor(() => app.url() === `/redundancy/protect?selected=${files.length}`, 'the short address');
		await waitForText('Where the copies go');
		const [input] = app.daemon.callsTo('query:redundancy.protect_targets') as {selection: {Files: string[]}}[];
		expect(input!.selection.Files.toSorted()).toEqual(files.map(file => file.id).toSorted());
	});

	test('the dashboard opens the page for every file at risk', async () => {
		const app = await mountApp({
			url: '/redundancy',
			answers: {
				'query:redundancy.summary': {
					volumes: [],
					library_totals: {at_risk_file_count: 3, total_at_risk_bytes: 9, replication_score: 0}
				},
				'query:redundancy.protect_targets': targets,
				'query:redundancy.protect_runs': {runs: []}
			}
		});
		await waitForText('3 files at risk');
		await click(button('Copy to another disk'));
		await waitFor(() => app.url() === '/redundancy/protect', 'the page');
		expect(app.daemon.callsTo('query:redundancy.protect_targets')).toEqual([{selection: 'AtRisk'}]);
	});
});
