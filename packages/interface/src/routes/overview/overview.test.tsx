import {afterEach, describe, expect, test} from 'bun:test';
import type {ClassSignal, Location, Volume} from '@wingdrive/ts-client';
import {
	allByRole,
	button,
	byText,
	captureMenus,
	cleanup,
	click,
	everyFormat,
	fakeDaemon,
	run,
	settle,
	waitFor,
	waitForText,
	type Answer
} from '../../__tests__/harness';
import {mountExplorer} from '../../__tests__/explorerHarness';
import {deviceFixture, libraryFixture, locationFixture, volumeFixture} from '../../__tests__/fixtures';

const {Overview} = await import('./index');
const {useVolumeIndexingStore} = await import('../../stores/volumeIndexingStore');

afterEach(cleanup);

const homelab = deviceFixture({
	id: 'device-homelab',
	slug: 'homelab',
	name: 'Homelab',
	is_current: false,
	is_paired: true,
	is_connected: true
});
const photos = locationFixture({
	id: 'location-photos',
	name: 'Photos',
	wing_path: {Physical: {device_slug: 'homelab', path: '/data/photos'}}
});
const dataVolume = volumeFixture({
	id: 'volume-data',
	name: 'Data',
	device_id: 'device-homelab',
	mount_point: '/data',
	total_capacity: 4000 * 1024 ** 3,
	available_space: 1000 * 1024 ** 3
});

function overview(answers: Record<string, Answer> = {}) {
	const daemon = fakeDaemon({
		'query:jobs.list': {jobs: []},
		'query:libraries.info': libraryFixture(),
		'query:locations.list': {locations: [locationFixture(), photos]},
		'query:devices.list': [deviceFixture(), homelab],
		'query:volumes.list': {volumes: [volumeFixture(), dataVolume]},
		'query:jobs.remote.all_devices': {jobs_by_device: {}},
		...answers
	});
	return mountExplorer(<Overview />, {daemon, path: null}).then(view => ({view, daemon}));
}

describe('the index bar of a volume', () => {
	const fingerprint = volumeFixture().fingerprint;
	const runs = {id: 'index-1', name: 'Job index-1', status: 'running', progress: 0.4, created_at: ''};
	afterEach(() => useVolumeIndexingStore.getState().clearVolumeJob(fingerprint));

	/** `job` is what the core says about the job when the app asks. */
	async function indexing(job: Answer) {
		const {daemon} = await overview({'query:jobs.info': job});
		await waitForText('System');
		useVolumeIndexingStore.getState().setVolumeJob(fingerprint, 'index-1');
		const progress = (job_id: string) => ({
			JobProgress: {job_id, generic_progress: {percentage: 0.4, completion: {completed: 8, bytes_completed: 1024}, performance: {rate: 2}}}
		});
		await run(() => daemon.emit(progress('another')));
		expect(document.body.textContent).not.toContain('Indexing: ');
		await run(() => daemon.emit(progress('index-1')));
		await waitForText('Indexing: 40.0%');
		return daemon;
	}

	test('goes away with the job', async () => {
		const daemon = await indexing(runs);
		await run(() => daemon.emit({JobCompleted: {job_id: 'index-1', output: {type: 'Success'}}}));
		await waitFor(() => !document.body.textContent?.includes('Indexing: '), 'the bar to go');
	});

	// The core does not store the index job of a volume, so it answers null once the job ended.
	test('goes away when the event about the end was lost', async () => {
		const daemon = await indexing(null);
		await run(() => daemon.emit('Refresh'));
		await waitFor(() => !document.body.textContent?.includes('Indexing: '), 'the bar to go');
	});

	test('stays while the job runs, and when the core gives no answer', async () => {
		for (const answer of [runs, () => { throw new Error('connection lost'); }]) {
			const daemon = await indexing(answer);
			await run(() => daemon.emit('Refresh'));
			await waitFor(() => daemon.callsTo('query:jobs.info').length > 0, 'the question to the core');
			await settle();
			expect(document.body.textContent).toContain('Indexing: 40.0%');
			cleanup();
		}
	});
});

describe('statistics', () => {
	test('shows a loading state until the library statistics arrive', async () => {
		let release: (value: unknown) => void = () => {};
		const {view} = await overview({'query:libraries.info': () => new Promise(resolve => (release = resolve))});
		expect(view.text()).toContain('Loading');
		expect(view.text()).not.toContain('Total Storage');
		release(libraryFixture());
		await waitForText('Total Storage');
	});

	test('derives used storage from capacity and free space, and counts devices from the device list', async () => {
		const {view} = await overview();
		await waitForText('Total Storage');
		const text = view.text();
		expect(text).toContain('1000.0 GBTotal Storage750.0 GB used');
		expect(text).toContain('120,000Files Indexed100,000 unique files');
		// The statistics say 1 device; the list has the paired peer too.
		expect(text).toContain('2Devices');
		expect(text).toContain('2Locations');
		expect(text).toContain('7Tags');
		expect(text).toContain('512.0 MBSidecar Storage5,000 files generated');
	});

	test('a library with nothing indexed shows zeros instead of NaN', async () => {
		const {view} = await overview({
			'query:libraries.info': libraryFixture({
				total_files: 0,
				unique_content_count: undefined,
				total_capacity: undefined,
				available_capacity: undefined,
				sidecar_count: undefined,
				sidecar_size: undefined,
				location_count: 0,
				tag_count: 0
			}),
			'query:locations.list': {locations: []},
			'query:volumes.list': {volumes: []}
		});
		await waitForText('Total Storage');
		expect(view.text()).not.toContain('NaN');
		expect(view.text()).toContain('0Locations');
	});
});

describe('devices and volumes', () => {
	test('each device lists its own volumes and locations', async () => {
		const {view} = await overview();
		await waitForText('Homelab');
		const text = view.text();
		expect(text).toContain('Work laptopThis device1 volume');
		expect(text.indexOf('Documents')).toBeGreaterThan(text.indexOf('Work laptop'));
		expect(text.indexOf('Documents')).toBeLessThan(text.indexOf('Homelab'));
		expect(text.indexOf('Photos')).toBeGreaterThan(text.indexOf('Homelab'));
		expect(text).toContain('3.9 TB1000.0 GB free');
	});

	test('a device without the pairing says so instead of showing its connection', async () => {
		const pairing = (knownThere: boolean) => ({
			devices: [
				{
					id: 'device-homelab',
					name: 'Homelab',
					isConnected: true,
					knownThere,
					health: knownThere
						? {severity: 'ok', reasons: []}
						: {severity: 'error', reasons: ['not_paired_there']}
				}
			],
			unpairedCallers: [],
			total: 1,
			connected: 1
		});
		const {daemon, view} = await overview({'query:network.devices.list': pairing(false)});
		await waitForText('Pair again');
		expect(button('Pair again').querySelector('svg')).not.toBeNull();

		daemon.answer('query:network.devices.list', pairing(true));
		daemon.emit({PairedDevicesChanged: {device_id: 'device-homelab'}});
		await waitFor(() => !view.text().includes('Pair again'));
	});

	test('refresh asks the daemon to re-read volume statistics without forcing', async () => {
		const {daemon} = await overview({'action:volumes.refresh.input': {volumes_refreshed: 2, volumes_failed: 0}});
		await waitForText('Homelab');
		await click(button('Refresh'));
		expect(daemon.callsTo('action:volumes.refresh.input')).toEqual([{force: false}]);
	});
});

describe('disk type of a volume', () => {
	const usb = volumeFixture({
		id: 'volume-usb',
		fingerprint: 'fp-usb',
		name: 'Backup',
		disk_type: 'HDD',
		class_evidence: {
			confidence: 'Low',
			signals: [
				{type: 'FileSystem', name: 'exfat'},
				{type: 'UsbBridge'},
				{type: 'Rotational'},
				{type: 'Probe', read_us: 9000, write_us: 12000, spread: true}
			]
		}
	});
	const open = async (volume: Volume, answers: Record<string, Answer> = {}) => {
		const result = await overview({'query:volumes.list': {volumes: [volume]}, ...answers});
		await waitForText(volume.name);
		return result;
	};
	const section = () => document.querySelector<HTMLElement>('section[aria-label^="Disk type of"]')!;

	test('names the type, the confidence and every signal behind it', async () => {
		await open(usb);
		const badge = button('Hard disk · Low confidence');
		expect(badge.getAttribute('aria-expanded')).toBe('false');
		await click(badge);
		expect(badge.getAttribute('aria-expanded')).toBe('true');
		const text = section().textContent!;
		expect(text).toContain('WingDrive detects: Hard disk. Low confidence.');
		expect([...section().querySelectorAll('li')].map((item) => item.textContent)).toEqual([
			'Filesystem: exfat',
			'Connected by USB: the adapter can hide the disk',
			'The system says that the disk spins',
			'Measured: 9000 µs for a random read all over the disk, 12000 µs for a flushed write'
		]);
		expect(button('Automatic').getAttribute('aria-pressed')).toBe('true');
	});

	test('a measurement says when its reads could come from the memory of the disk', async () => {
		const signals: ClassSignal[] = [{type: 'Probe', read_us: 460, write_us: 9600, spread: false}];
		await open({...usb, class_evidence: {confidence: 'Low', signals}});
		await click(button('Hard disk · Low confidence'));
		expect(section().textContent).toContain(
			'Measured: 460 µs for a random read in a new file, 9600 µs for a flushed write'
		);
	});

	test('says so when nothing is known, instead of naming a type', async () => {
		await open({...usb, disk_type: undefined, class_evidence: undefined});
		await click(button('Unknown disk type'));
		expect(section().textContent).toContain('WingDrive cannot tell what this disk is.');
		expect(section().textContent).toContain('There is no information about this disk.');
	});

	test('a choice wins over the suggestion, and removing it brings the suggestion back', async () => {
		const chosen: Volume = {...usb, user_class: 'SSD'};
		const {daemon} = await open(usb, {'action:volumes.set_class.input': {volume: chosen}});
		await click(button('Hard disk · Low confidence'));
		const update = (resource: Volume) =>
			run(() => daemon.emit({ResourceChanged: {resource_type: 'volume', resource, metadata: null}}));

		await click(button('SSD'));
		await update(chosen);
		await waitForText('SSD · Set by you');
		expect(section().textContent).toContain('WingDrive detects: Hard disk. Low confidence.');
		expect(button('SSD').getAttribute('aria-pressed')).toBe('true');
		// The same choice again asks for nothing.
		await click(button('SSD'));

		await click(button('Automatic'));
		await update({...usb, user_class: null});
		await waitForText('Hard disk · Low confidence');
		expect(daemon.callsTo('action:volumes.set_class.input')).toEqual([
			{volume_id: 'volume-usb', class: 'SSD'},
			{volume_id: 'volume-usb', class: null}
		]);
	});

	test('measures only when asked, and says why it failed', async () => {
		const {daemon, view} = await open(usb, {
			'action:volumes.speed_test.input': () => Promise.reject(new Error('disk full'))
		});
		await click(button('Hard disk · Low confidence'));
		expect(section().textContent).toContain('up to 10 MB');
		expect(daemon.callsTo('action:volumes.speed_test.input')).toEqual([]);
		await click(button('Measure the disk'));
		await waitFor(() => document.body.textContent?.includes('disk full'));
		expect(daemon.callsTo('action:volumes.speed_test.input')).toEqual([{fingerprint: 'fp-usb'}]);

		daemon.answer('action:volumes.speed_test.input', {});
		await click(button('Measure the disk'));
		await waitFor(() => document.body.textContent?.includes('Measured Backup'));
		expect(view.text()).toContain('Measure the disk');
	});

	test('a failed choice keeps the old one and says so', async () => {
		await open(usb, {'action:volumes.set_class.input': () => Promise.reject(new Error('database is locked'))});
		await click(button('Hard disk · Low confidence'));
		await click(button('Virtual'));
		await waitFor(() => document.body.textContent?.includes('database is locked'));
		expect(button('Automatic').getAttribute('aria-pressed')).toBe('true');
	});

	test('offers neither the test on a read-only disk nor a choice that cannot be kept', async () => {
		await open({...usb, is_read_only: true, is_tracked: false});
		await click(button('Hard disk · Low confidence'));
		expect(section().textContent).toContain('read-only, so WingDrive does not measure it');
		expect(section().textContent).toContain('Track this volume to choose its type.');
		expect(section().querySelectorAll('button')).toHaveLength(0);
	});

	test('the disk of another device is chosen there, and a cloud volume has no disk to name', async () => {
		const bucket = volumeFixture({id: 'volume-s3', name: 'Bucket', cloud_identifier: 'bucket'});
		const {view} = await overview({
			'query:volumes.list': {volumes: [{...usb, device_id: 'device-homelab'}, bucket]}
		});
		await waitForText('Backup');
		await click(button('Hard disk · Low confidence'));
		expect(section().textContent).toContain('Choose the type on the device that has this disk.');
		expect(section().querySelectorAll('button')).toHaveLength(0);
		expect(view.text()).toContain('Bucket');
		expect(view.text()).not.toContain('SSD ·');
	});
});

describe('location inspector', () => {
	async function openDocuments(answers: Record<string, Answer> = {}, location: Partial<Location> = {}) {
		const result = await overview({
			'query:locations.list': {locations: [locationFixture(location), photos]},
			...answers
		});
		await waitForText('Homelab');
		await click(byText('Documents'));
		await waitForText('Scan State');
		return result;
	}

	test('selecting a location opens its details beside the dashboard', async () => {
		const {view} = await openDocuments();
		const text = view.text();
		expect(text).toContain('Path/home/user/Documents');
		expect(text).toContain('Total Files4,200');
		expect(text).toContain('Total Size12 GB');
		expect(text).toContain('Scan StateIdle');
		expect(text).toContain('ModeDeep');
	});

	test('reindex offers a quick and a full scan of this location', async () => {
		const menus = captureMenus();
		const {daemon} = await openDocuments({'action:locations.rescan.input': {}});
		await click(button('Reindex location'));
		expect(menus.labels()).toHaveLength(2);
		const [quick, full] = menus.labels();
		await menus.choose(quick!);
		await menus.choose(full!);
		expect(daemon.callsTo('action:locations.rescan.input')).toEqual([
			{location_id: 'location-documents', full_rescan: false},
			{location_id: 'location-documents', full_rescan: true}
		]);
	});

	test('a job can be run now, and switched off while keeping its other settings', async () => {
		const {daemon} = await openDocuments(
			{'action:locations.triggerJob.input': {}, 'action:locations.update.input': {}},
			{job_policies: {thumbnail: {enabled: true, sizes: [256], regenerate: false}} as Location['job_policies']}
		);
		await click(button(/^Jobs/));
		await waitForText('Generate Thumbnails');

		const row = byText('Generate Thumbnails').closest('.rounded-lg')!;
		const [toggle, runNow] = [...row.querySelectorAll('button')];
		await click(runNow!);
		expect(daemon.callsTo('action:locations.triggerJob.input')).toEqual([
			{location_id: 'location-documents', job_type: 'thumbnail', force: false}
		]);

		await click(toggle!);
		expect(daemon.callsTo('action:locations.update.input')).toEqual([
			{
				id: 'location-documents',
				name: null,
				job_policies: {thumbnail: {enabled: false, sizes: [256], regenerate: false}}
			}
		]);
	});

	test('a location makes its proxies, and offers nothing that the daemon cannot make', async () => {
		const {daemon} = await openDocuments({
			'query:media.formats': everyFormat,
			'action:locations.triggerJob.input': {},
			'action:locations.update.input': {}
		});
		await click(button(/^Jobs/));
		await waitForText('Speech to Text');
		const kinds = [
			['Generate Thumbstrips', 'thumbstrip'],
			['Generate Proxies', 'proxy'],
			['Speech to Text', 'speech_to_text']
		] as const;
		for (const [label, kind] of kinds) {
			const row = byText(label).closest('.rounded-lg')!;
			const [toggle] = [...row.querySelectorAll('button')];
			await click(toggle!);
			const sent = daemon.callsTo('action:locations.update.input').at(-1) as {
				job_policies: Record<string, {enabled: boolean}>;
			};
			expect(Object.keys(sent.job_policies)).toEqual([kind]);
		}
		cleanup();

		const enabled = {proxy: {enabled: true, regenerate: false}} as Location['job_policies'];
		const proxies = everyFormat.derivatives.filter((entry) => entry.kind === 'proxy');
		const released = await openDocuments(
			{'query:media.formats': {derivatives: proxies}, 'action:locations.triggerJob.input': {}},
			{job_policies: enabled}
		);
		await click(button(/^Jobs/));
		await waitForText('Generate Proxies');
		const row = byText('Generate Proxies').closest('.rounded-lg')!;
		await click([...row.querySelectorAll('button')][1]!);
		expect(released.daemon.callsTo('action:locations.triggerJob.input')).toEqual([
			{location_id: 'location-documents', job_type: 'proxy', force: false}
		]);
		expect(document.body.textContent).not.toContain('Speech to Text');
		expect(document.body.textContent).not.toContain('Generate Thumbstrips');
	});

	test('removing a location asks first and then names the location', async () => {
		const {daemon} = await openDocuments({'action:locations.remove.input': {}});
		await click(button(/^More/));
		await waitForText('Danger Zone');
		await click(button('Remove Location'));
		// The dialog repeats the label on its confirm button.
		const confirm = await waitFor(() => {
			const all = allByRole('button', 'Remove Location');
			return all.length > 1 ? all[all.length - 1] : null;
		}, 'the confirm button');
		expect(daemon.callsTo('action:locations.remove.input')).toEqual([]);
		await click(confirm);
		await waitFor(() => daemon.callsTo('action:locations.remove.input').length === 1, 'the removal request');
		expect(daemon.callsTo('action:locations.remove.input')).toEqual([{location_id: 'location-documents'}]);
	});
});
