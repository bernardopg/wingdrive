import {afterEach, describe, expect, mock, test} from 'bun:test';
import {
	allByRole,
	button,
	byText,
	cleanup,
	click,
	fakeDaemon,
	fakePlatform,
	mount,
	openDialog,
	type,
	waitFor,
	waitForText,
	type Answer,
	type FakeDaemon
} from '../../../__tests__/harness';
import {laptopPath} from '../../../__tests__/explorerHarness';
import {volumeFixture} from '../../../__tests__/fixtures';
import type {Platform} from '../../../contexts/PlatformContext';

const {Dialogs, Toaster, TooltipProvider} = await import('@wingdrive/primitives');
const {useAddStorageDialog} = await import('./AddStorageModal');

afterEach(cleanup);

const safe = {risk_level: 'low', warnings: [], suggested_alternative: null};
const risky = (message: string) => ({
	risk_level: 'high',
	warnings: [{message, suggestion: 'Pick a subfolder'}],
	suggested_alternative: {volume_fingerprint: 'fp-root', volume_name: 'System', message: 'Index the volume instead'}
});
const usb = volumeFixture({id: 'volume-usb', fingerprint: 'fp-usb', name: 'USB', mount_point: '/run/media/usb', is_tracked: false});

async function open(
	answers: Record<string, Answer> = {},
	options: {platform?: Partial<Platform>; onAdded?: (path: unknown) => void; initialPath?: string} = {}
): Promise<FakeDaemon> {
	const daemon = fakeDaemon({
		'query:locations.suggested': {locations: [{name: 'Pictures', path: '/home/user/Pictures', wing_path: laptopPath('/home/user/Pictures')}]},
		'query:volumes.list': {volumes: [usb]},
		'query:locations.validate_path': safe,
		'action:locations.add.input': {path: laptopPath('/home/user/Pictures')},
		...answers
	});
	await mount(
		<TooltipProvider>
			<Dialogs />
			<Toaster />
		</TooltipProvider>,
		{daemon, platform: fakePlatform(options.platform)}
	);
	await openDialog(() => useAddStorageDialog(options.onAdded, options.initialPath));
	return daemon;
}

const choose = (label: string) => click(byText(label).closest('button')!);
const pathInput = () => document.body.querySelector<HTMLInputElement>('input[placeholder="Type or paste a folder path"]')!;
const added = (daemon: FakeDaemon) => daemon.callsTo('action:locations.add.input') as Array<Record<string, unknown>>;
const local = (path: string) => ({Physical: {device_slug: 'local', path}});

/** Go from the first step to the configuration of a typed path. */
async function configure(path: string) {
	await choose('Local Folder');
	await type(pathInput(), path);
	await click(button('Continue'));
	await waitForText('Configure Location');
}

describe('local folder', () => {
	test('a typed path is added with the folder name, deep indexing and the preset jobs', async () => {
		const onAdded = mock((_path: unknown) => {});
		const daemon = await open({}, {onAdded});
		await configure('/home/user/Pictures/');
		expect(document.body.querySelector<HTMLInputElement>('input[name="name"]')!.value).toBe('Pictures');

		await click(button('Add Location'));
		await waitFor(() => onAdded.mock.calls.length === 1, 'the added callback');
		expect(daemon.callsTo('query:locations.validate_path')).toEqual([{path: local('/home/user/Pictures/')}]);
		expect(added(daemon)).toHaveLength(1);
		expect(added(daemon)[0]).toMatchObject({path: local('/home/user/Pictures/'), name: 'Pictures', mode: 'Deep'});
		expect(Object.keys(added(daemon)[0]!.job_policies as object).length).toBe(2);
		expect(onAdded.mock.calls[0]![0]).toEqual(laptopPath('/home/user/Pictures'));
	});

	test('a Windows path is named after its last folder', async () => {
		await open();
		await configure('C:\\Users\\ana\\Documents');
		expect(document.body.querySelector<HTMLInputElement>('input[name="name"]')!.value).toBe('Documents');
	});

	test('an empty path does not continue', async () => {
		await open();
		await choose('Local Folder');
		await type(pathInput(), '   ');
		await click(button('Continue'));
		expect(document.body.textContent).not.toContain('Configure Location');
	});

	test('a suggested location and the folder picker both fill the path', async () => {
		const daemon = await open({}, {platform: {openDirectoryPickerDialog: async () => '/mnt/data/Videos'} as Partial<Platform>});
		await choose('Local Folder');
		await click(button(/^Pictures/));
		await waitForText('Configure Location');
		await click(button('Back'));
		await click(button('Choose a folder to add'));
		await waitForText('Configure Location');
		await click(button('Add Location'));
		await waitFor(() => added(daemon).length === 1, 'the add request');
		expect(added(daemon)[0]).toMatchObject({path: local('/mnt/data/Videos'), name: 'Videos'});
	});

	test('the shallow preset sends no job policy', async () => {
		const daemon = await open();
		await configure('/home/user/Pictures');
		await click(button(/^Shallow/));
		await click(button('Add Location'));
		await waitFor(() => added(daemon).length === 1, 'the add request');
		expect(added(daemon)[0]).toMatchObject({mode: 'Shallow', job_policies: {}});
	});

	test('opened on a folder, it starts at the configuration of that folder', async () => {
		await open({}, {initialPath: '/home/user/Music'});
		expect(document.body.textContent).toContain('Configure Location');
		expect(document.body.querySelector<HTMLInputElement>('input[name="name"]')!.value).toBe('Music');
	});

	test('a refusal from the daemon is shown and the dialog stays open', async () => {
		await open({
			'action:locations.add.input': () => {
				throw new Error('location already exists');
			}
		});
		await configure('/home/user/Pictures');
		await click(button('Add Location'));
		await waitForText('location already exists');
		expect(document.body.textContent).toContain('Configure Location');
	});

	test('after a refusal the same folder can be tried again without editing anything', async () => {
		let busy = true;
		const daemon = await open({
			'action:locations.add.input': () => {
				if (busy) throw new Error('indexer is busy');
				return {path: laptopPath('/home/user/Pictures')};
			}
		});
		await configure('/home/user/Pictures');
		await click(button('Add Location'));
		await waitForText('indexer is busy');

		busy = false;
		expect((button('Add Location') as HTMLButtonElement).disabled).toBe(false);
		await click(button('Add Location'));
		await waitFor(() => added(daemon).length === 2, 'the second attempt');
		expect(document.body.textContent).not.toContain('indexer is busy');
	});
});

describe('risky paths', () => {
	test('a risky path is not added until the user confirms', async () => {
		const daemon = await open({'query:locations.validate_path': risky('This is the system root')});
		await configure('/');
		await click(button('Add Location'));
		await waitForText('High Risk Path Detected');
		expect(document.body.textContent).toContain('This is the system root');
		expect(added(daemon)).toEqual([]);

		await click(button('Proceed Anyway'));
		await waitFor(() => added(daemon).length === 1, 'the add request');
		expect(added(daemon)[0]).toMatchObject({path: local('/')});
	});

	test('the suggested volume can be indexed instead, and nothing is added as a location', async () => {
		const daemon = await open({
			'query:locations.validate_path': risky('This is the system root'),
			'action:volumes.index.input': {message: 'queued'}
		});
		await configure('/');
		await click(button('Add Location'));
		await waitForText('Index the volume instead');
		await click(button('Index Volume: System'));
		await waitFor(() => daemon.callsTo('action:volumes.index.input').length === 1, 'the index request');
		expect(daemon.callsTo('action:volumes.index.input')).toEqual([{fingerprint: 'fp-root', scope: 'Recursive'}]);
		expect(added(daemon)).toEqual([]);
	});

	test('a warning does not carry over to another path', async () => {
		let verdict: unknown = risky('This is the system root');
		const daemon = await open({'query:locations.validate_path': () => verdict});
		await configure('/');
		await click(button('Add Location'));
		await waitForText('High Risk Path Detected');

		// Go back and pick a different folder that has its own warning.
		await click(button('Back'));
		verdict = risky('This folder holds the operating system');
		await type(pathInput(), '/usr');
		await click(button('Continue'));
		await waitForText('Configure Location');
		expect(document.body.textContent).not.toContain('High Risk Path Detected');
		expect(allByRole('button', 'Proceed Anyway')).toHaveLength(0);

		await click(button('Add Location'));
		await waitForText('This folder holds the operating system');
		expect(added(daemon)).toEqual([]);
	});

	test('validation that cannot run does not block the add', async () => {
		const daemon = await open({
			'query:locations.validate_path': () => {
				throw new Error('validator unavailable');
			}
		});
		await configure('/home/user/Pictures');
		await click(button('Add Location'));
		await waitFor(() => added(daemon).length === 1, 'the add request');
	});
});

describe('external drive', () => {
	test('tracks the drive and adds its mount point as a location', async () => {
		const onAdded = mock((_path: unknown) => {});
		const daemon = await open(
			{'action:volumes.track.input': {}, 'action:locations.add.input': {path: laptopPath('/run/media/usb')}},
			{onAdded}
		);
		await choose('External Drive');
		await click(button(/USB/));
		await waitFor(() => onAdded.mock.calls.length === 1, 'the added callback');
		expect(daemon.callsTo('action:volumes.track.input')).toEqual([{fingerprint: 'fp-usb', display_name: 'USB'}]);
		expect(added(daemon)).toEqual([{path: local('/run/media/usb'), name: 'USB', mode: 'Deep', job_policies: {}}]);
	});

	test('a drive that cannot be tracked reports the reason', async () => {
		const daemon = await open({
			'action:volumes.track.input': () => {
				throw new Error('volume is read-only');
			}
		});
		await choose('External Drive');
		await click(button(/USB/));
		await waitForText('volume is read-only');
		expect(added(daemon)).toEqual([]);
	});

	test('says so when no untracked drive is connected', async () => {
		await open({'query:volumes.list': {volumes: []}});
		await choose('External Drive');
		await waitForText('No untracked external drives found');
	});
});

describe('cloud storage', () => {
	const field = (name: string) => document.body.querySelector<HTMLInputElement>(`[name="${name}"]`)!;

	test('an S3 bucket becomes a volume and a location rooted at the bucket', async () => {
		const daemon = await open({
			'action:volumes.add_cloud.input': {},
			'action:locations.add.input': {path: {Cloud: {service: 's3', identifier: 'photos', path: ''}}}
		});
		await choose('Cloud Storage');
		await click(button(/^Amazon S3|^S3/));
		await waitForText('Bucket');
		await type(field('display_name'), 'Photo archive');
		await type(field('bucket'), 'photos');
		await type(field('region'), 'us-east-1');
		await type(field('access_key_id'), 'AKIAEXAMPLE');
		await type(field('secret_access_key'), 'secret');
		await click(allByRole('button', 'Add Storage').pop()!);
		await waitFor(() => added(daemon).length === 1, 'the location request');
		expect(daemon.callsTo('action:volumes.add_cloud.input')).toEqual([
			{
				service: 's3',
				display_name: 'Photo archive',
				config: {
					type: 'S3',
					bucket: 'photos',
					region: 'us-east-1',
					access_key_id: 'AKIAEXAMPLE',
					secret_access_key: 'secret',
					endpoint: null
				}
			}
		]);
		expect(added(daemon)[0]).toEqual({
			path: {Cloud: {service: 's3', identifier: 'photos', path: ''}},
			name: 'Photo archive',
			mode: 'Deep',
			job_policies: {}
		});
	});

	test('a rejected connection shows the reason and adds no location', async () => {
		const daemon = await open({
			'action:volumes.add_cloud.input': () => {
				throw new Error('access denied for bucket photos');
			}
		});
		await choose('Cloud Storage');
		await click(button(/^Amazon S3|^S3/));
		await waitForText('Bucket');
		await type(field('display_name'), 'Photo archive');
		await type(field('bucket'), 'photos');
		await type(field('region'), 'us-east-1');
		await type(field('access_key_id'), 'AKIAEXAMPLE');
		await type(field('secret_access_key'), 'secret');
		await click(allByRole('button', 'Add Storage').pop()!);
		await waitForText('access denied for bucket photos');
		expect(added(daemon)).toEqual([]);
	});

	test('a retry after the location failed does not create the volume again', async () => {
		let locationFails = true;
		const daemon = await open({
			'action:volumes.add_cloud.input': {},
			'action:locations.add.input': () => {
				if (locationFails) throw new Error('indexer is busy');
				return {path: {Cloud: {service: 's3', identifier: 'photos', path: ''}}};
			}
		});
		await choose('Cloud Storage');
		await click(button(/^Amazon S3|^S3/));
		await waitForText('Bucket');
		await type(field('display_name'), 'Photo archive');
		await type(field('bucket'), 'photos');
		await type(field('region'), 'us-east-1');
		await type(field('access_key_id'), 'AKIAEXAMPLE');
		await type(field('secret_access_key'), 'secret');
		await click(allByRole('button', 'Add Storage').pop()!);
		await waitForText('indexer is busy');
		expect(daemon.callsTo('action:volumes.add_cloud.input')).toHaveLength(1);

		locationFails = false;
		await click(allByRole('button', 'Add Storage').pop()!);
		await waitFor(() => added(daemon).length === 2, 'the second location request');
		expect(daemon.callsTo('action:volumes.add_cloud.input')).toHaveLength(1);

	});

	test('changing the connection after a failure creates the new volume', async () => {
		const daemon = await open({
			'action:volumes.add_cloud.input': {},
			'action:locations.add.input': () => {
				throw new Error('indexer is busy');
			}
		});
		await choose('Cloud Storage');
		await click(button(/^Amazon S3|^S3/));
		await waitForText('Bucket');
		await type(field('display_name'), 'Photo archive');
		await type(field('bucket'), 'photos');
		await type(field('region'), 'us-east-1');
		await type(field('access_key_id'), 'AKIAEXAMPLE');
		await type(field('secret_access_key'), 'secret');
		await click(allByRole('button', 'Add Storage').pop()!);
		await waitForText('indexer is busy');
		await type(field('bucket'), 'videos');
		await click(allByRole('button', 'Add Storage').pop()!);
		await waitFor(() => daemon.callsTo('action:volumes.add_cloud.input').length === 2, 'the second volume');
		expect((daemon.callsTo('action:volumes.add_cloud.input')[1] as {config: {bucket: string}}).config.bucket).toBe('videos');
	});
});
