import {afterEach, describe, expect, mock, test} from 'bun:test';
import type {File} from '@wingdrive/ts-client';
import {
	allByRole,
	button,
	captureMenus,
	cleanup,
	click,
	everyFormat,
	fakeDaemon,
	fakePlatform,
	fileFixture,
	mount,
	waitFor
} from '../../../__tests__/harness';

const {JobsProvider} = await import('../../JobManager/hooks/JobsContext');
const {FileInspector} = await import('./FileInspector');
const {MultiFileInspector} = await import('./MultiFileInspector');

afterEach(cleanup);

const identity = {
	uuid: 'content-1',
	kind: 'image',
	content_hash: 'abcdef0123456789',
	integrity_hash: 'ffee',
	mime_type_id: 1,
	text_content: null,
	total_size: 4096,
	entry_count: 2,
	first_seen_at: '2026-01-01T00:00:00Z',
	last_verified_at: '2026-01-05T00:00:00Z'
} as File['content_identity'];

const vacation = {
	id: 'tag-1',
	canonical_name: 'vacation',
	display_name: 'Vacation',
	formal_name: null,
	abbreviation: null,
	aliases: [],
	namespace: null,
	tag_type: 'Standard',
	color: '#ff0000',
	icon: null,
	description: null,
	is_organizational_anchor: false,
	privacy_level: 'Normal',
	search_weight: 1,
	attributes: {},
	composition_rules: [],
	created_at: '2026-01-01T00:00:00Z',
	updated_at: '2026-01-01T00:00:00Z',
	created_by_device: 'device-1'
} as unknown as File['tags'][number];

const photo = () =>
	fileFixture({
		name: 'beach',
		extension: 'jpg',
		content_kind: 'image',
		content_identity: {...identity!, text_content: 'TICKET 42'},
		tags: [vacation],
		image_media_data: {
			uuid: 'media-1',
			width: 4000,
			height: 3000,
			blurhash: null,
			date_taken: '2025-07-04T10:00:00Z',
			latitude: -19.92,
			longitude: -43.94,
			camera_make: 'Fuji',
			camera_model: 'X-T5',
			lens_model: 'XF 23mm',
			focal_length: '23mm',
			aperture: 'f/2',
			shutter_speed: '1/250',
			iso: 200,
			orientation: 1,
			color_space: 'sRGB',
			color_profile: 'Display P3',
			bit_depth: '8',
			artist: 'Ana',
			copyright: null,
			description: null
		},
		sidecars: [
			{id: 1, content_uuid: 'content-1', kind: 'thumb', variant: 'grid@1x', format: 'webp', status: 'ready', size: 1234, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z'},
			{id: 2, content_uuid: 'content-1', kind: 'ocr', variant: 'default', format: 'txt', status: 'pending', size: 0, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z'}
		]
	});

const video = () =>
	fileFixture({
		name: 'clip',
		extension: 'mp4',
		content_kind: 'video',
		duration_seconds: 125,
		content_identity: {...identity!, kind: 'video'},
		video_media_data: {
			uuid: 'video-1',
			width: 1920,
			height: 1080,
			blurhash: null,
			duration_seconds: 125,
			bit_rate: 8_000_000,
			codec: 'h264',
			pixel_format: 'yuv420p',
			color_space: 'bt709',
			color_range: null,
			color_primaries: null,
			color_transfer: null,
			fps_num: 30000,
			fps_den: 1001,
			audio_codec: 'aac',
			audio_channels: 'stereo',
			audio_sample_rate: 48000,
			audio_bit_rate: 128000,
			title: null,
			artist: null,
			album: null,
			creation_time: null,
			date_captured: '2025-03-01T12:00:00Z'
		}
	});

const cloudCopy = () =>
	fileFixture({
		name: 'beach',
		extension: 'jpg',
		is_local: false,
		wing_path: {Cloud: {service: 'google_drive', identifier: 'me@example.com', path: 'Photos/beach.jpg'}} as File['wing_path']
	});

function inspect(file: File, answers: Record<string, unknown> = {}, platform = fakePlatform()) {
	const daemon = fakeDaemon({
		'query:files.by_id': file,
		'query:jobs.list': {jobs: []},
		'query:devices.list': [],
		'query:media.formats': everyFormat,
		...answers
	});
	return mount(<FileInspector file={file} />, {
		daemon,
		platform,
		wrap: children => <JobsProvider>{children}</JobsProvider>
	}).then(view => ({view, daemon}));
}

test('multi-selection summarizes sizes, counts repeated tags and updates when selection changes', async () => {
	const first = {...photo(), size: 1024, created_at: '2026-01-02T12:00:00Z', modified_at: '2026-01-05T12:00:00Z'};
	const extra = {...vacation, id: 'tag-2', canonical_name: 'to-review', color: null};
	const second = fileFixture({
		name: 'map', extension: 'jpg', content_kind: 'image', size: 2048, tags: [vacation, extra],
		created_at: '2026-01-03T12:00:00Z', modified_at: first.modified_at
	});
	const third = fileFixture({
		name: 'plan', extension: 'txt', content_kind: 'text', size: 1024, tags: [vacation],
		created_at: first.created_at, modified_at: first.modified_at
	});
	const view = await mount(<MultiFileInspector files={[first, second, third]} />);
	expect(view.host.querySelector('h2')?.textContent).toBe('3 Items Selected');
	expect(view.text()).toContain('4 KB');
	expect(view.text()).toContain('Image2');
	expect(view.text()).toContain('Text1');
	const chips = [...view.host.querySelectorAll<HTMLElement>('div.transition-opacity')];
	expect(chips.map(chip => [chip.textContent, chip.style.opacity])).toEqual([['vacation', '1'], ['to-review(1)', '0.5']]);
	expect(view.text()).toContain(`${new Date(first.created_at).toLocaleDateString()} - ${new Date(second.created_at).toLocaleDateString()}`);
	expect(view.text()).toContain(new Date(first.modified_at).toLocaleDateString());

	await view.rerender(<MultiFileInspector files={[third]} />);
	expect(view.host.querySelector('h2')?.textContent).toBe('1 Items Selected');
	expect(view.text()).toContain('1 KB');
	expect(view.text()).not.toContain('to-review');
	expect(view.text()).not.toContain('Image2');
}, 15_000);

describe('overview', () => {
	test('a photo shows what the camera recorded and where', async () => {
		const {view} = await inspect(photo());
		const text = view.text();
		expect(text).toContain('beach.jpg');
		expect(text).toContain('12.0 MP • 4000 × 3000');
		expect(text).toContain('CameraFuji X-T5');
		expect(text).toContain('LensXF 23mm');
		expect(text).toContain('Aperturef/2');
		expect(text).toContain('Shutter Speed1/250');
		expect(text).toContain('TakenJul 4, 2025');
		expect(text).toContain('-19.9200, -43.9400');
		expect(text).toContain('Extracted TextTICKET 42');
	});

	test('a video shows resolution, duration, frame rate and audio track', async () => {
		const {view} = await inspect(video());
		const text = view.text();
		expect(text).toContain('Resolution1920 × 1080');
		expect(text).toContain('Duration2:05');
		expect(text).toContain('Frame Rate29.97 fps');
		expect(text).toContain('Bitrate8 Mbps');
		expect(text).toContain('Audioaac · stereo');
		expect(text).toContain('CapturedMar 1, 2025');
	});

	test('a folder shows its content total, not the size of the directory entry', async () => {
		const {view} = await inspect(
			fileFixture({name: 'Photos', extension: null, kind: 'Directory', content_kind: 'unknown', size: 4096, directory_size: 5_000_000})
		);
		expect(view.text()).toContain('Size5 MB');
		expect(view.text()).toContain('KindFolder');
	});

	test('a file that was not indexed yet cannot be tagged', async () => {
		const {view} = await inspect(fileFixture({content_identity: null}));
		expect(view.text()).toContain('Tags are available after indexing this location');
		expect(allByRole('button', '+ Add tags')).toHaveLength(0);
	});

	test('shows the newer data the daemon has for the file', async () => {
		const stale = fileFixture({name: 'draft', extension: 'txt', size: 10});
		const {view} = await inspect(stale, {'query:files.by_id': {...stale, size: 3 * 1024 * 1024}});
		await waitFor(() => view.text().includes('Size3 MB'), 'the refreshed size');
	});
});

describe('quick actions', () => {
	test('favorite sends the new state and flips the button', async () => {
		const file = photo();
		const {daemon} = await inspect(file, {'action:metadata.set_favorite.input': {}});
		await click(button('Add to favorites'));
		expect(daemon.callsTo('action:metadata.set_favorite.input')).toEqual([{entry_uuid: file.id, is_favorite: true}]);
		expect(allByRole('button', 'Remove from favorites')).toHaveLength(1);
	});

	test('favorite goes back when the daemon refuses', async () => {
		const {daemon} = await inspect(photo(), {
			'action:metadata.set_favorite.input': () => {
				throw new Error('library is read-only');
			}
		});
		await click(button('Add to favorites'));
		expect(daemon.callsTo('action:metadata.set_favorite.input')).toHaveLength(1);
		await waitFor(() => allByRole('button', 'Add to favorites').length === 1, 'the favorite button to revert');
	});

	test('share hands the path on this machine to the host', async () => {
		const shareFiles = mock(async (_paths: string[]) => {});
		const file = fileFixture({name: 'budget', extension: 'pdf'});
		await inspect(file, {}, fakePlatform({shareFiles}));
		await click(button('Share'));
		expect(shareFiles.mock.calls).toEqual([[['/home/user/Documents/budget.pdf']]]);
	});

	test('share is not offered without host support, for another device, or inside an archive', async () => {
		const shareFiles = async () => {};
		await inspect(fileFixture());
		expect(allByRole('button', 'Share')).toHaveLength(0);
		cleanup();

		await inspect(cloudCopy(), {}, fakePlatform({shareFiles}));
		expect(allByRole('button', 'Share')).toHaveLength(0);
		cleanup();

		await inspect(fileFixture({archive: '/home/user/backup.zip'}), {}, fakePlatform({shareFiles}));
		expect(allByRole('button', 'Share')).toHaveLength(0);
		// Archive members are read-only copies.
		expect(allByRole('button', 'Add to favorites')).toHaveLength(0);
	});

	test('the jobs menu of a video offers video jobs only and starts the chosen one', async () => {
		const menus = captureMenus();
		const file = video();
		const {daemon} = await inspect(file, {'action:media.proxy.generate.input': {}});
		await click(button('Processing Jobs'));
		expect(menus.labels()).toEqual([
			'Generate Subtitles',
			'Generate Thumbstrip',
			'Generate Scrubbing Proxy',
			'---',
			'Regenerate Thumbnails'
		]);
		await menus.choose('Generate Scrubbing Proxy');
		expect(daemon.callsTo('action:media.proxy.generate.input')).toEqual([
			{entry_uuid: file.id, resolution: 'scrubbing', force: false, use_hardware_accel: true}
		]);
	});

	test('a document has only thumbnails, and only when the daemon can draw it', async () => {
		const menus = captureMenus();
		await inspect(fileFixture({extension: 'pdf', content_kind: 'document'}));
		await click(button('Processing Jobs'));
		expect(menus.labels()).toEqual(['Regenerate Thumbnails']);
		cleanup();
		await inspect(fileFixture({extension: 'docx', content_kind: 'document'}));
		expect(allByRole('button', 'Processing Jobs')).toHaveLength(0);
	});

	test('only what the daemon can make is offered', async () => {
		const menus = captureMenus();
		// A released build: no speech recognition, and no table entry for text recognition.
		const formats = everyFormat.derivatives.filter((entry) => entry.kind !== 'transcript');
		await inspect(video(), {'query:media.formats': {derivatives: formats}});
		await click(button('Processing Jobs'));
		expect(menus.labels()).not.toContain('Generate Subtitles');
		expect(menus.labels()).toContain('Generate Thumbstrip');
		cleanup();

		await inspect(photo(), {'query:media.formats': {derivatives: []}});
		expect(allByRole('button', 'Processing Jobs')).toHaveLength(0);
		expect(allByRole('button', 'Regenerate Thumbnails')).toHaveLength(0);
	});
});

describe('processing and tags', () => {
	test('subtitles are requested for audio with the base model', async () => {
		const file = fileFixture({name: 'talk', extension: 'mp3', content_kind: 'audio', content_identity: {...identity!, kind: 'audio'}});
		const {daemon} = await inspect(file, {'action:media.speech.transcribe.input': {}});
		await click(button('Generate Subtitles'));
		expect(daemon.callsTo('action:media.speech.transcribe.input')).toEqual([
			{entry_uuid: file.id, model: 'base', language: null}
		]);
	});

	test('removing a tag names the file and the tag', async () => {
		const file = photo();
		const {daemon} = await inspect(file, {'action:tags.unapply.input': {}});
		await click(button('Remove tag'));
		const sent = daemon.callsTo('action:tags.unapply.input');
		expect(sent).toHaveLength(1);
		expect(JSON.stringify(sent[0])).toContain(file.id);
		expect(JSON.stringify(sent[0])).toContain('tag-1');
	});
});

describe('tabs', () => {
	test('sidecars lists each derivative with its variant, size and format', async () => {
		const {view} = await inspect(photo());
		await click(button(/Sidecars/));
		expect(view.text()).toContain('thumbgrid@1x · 1 KBWEBP');
		expect(view.text()).toContain('ocrdefault · 0 BTXT');
	});

	test('instances groups copies by device and survives a copy on an unlisted device', async () => {
		const file = photo();
		const {view} = await inspect(file, {
			'query:devices.list': [{id: 'device-1', slug: 'laptop', name: 'Work laptop', os: 'linux', hardware_model: null}],
			'query:files.alternate_instances': {instances: [file, cloudCopy()], total_count: 2}
		});
		await click(button(/Instances/));
		await waitFor(() => view.text().includes('Work laptop'), 'the device group');
		// The cloud copy belongs to no listed device: its group falls back to the slug.
		expect(view.text()).toContain('cloud');
		expect(view.host.querySelector('[title="google_drive://me@example.com/Photos/beach.jpg"]')).not.toBeNull();
		expect(view.host.querySelector('[title="/home/user/Documents/beach.jpg"]')).not.toBeNull();
	});

	test('instances explains a file that was not hashed and a file with a single copy', async () => {
		const {view} = await inspect(fileFixture({content_identity: null}));
		await click(button(/Instances/));
		expect(view.text()).toContain('has not been content-hashed yet');
		cleanup();

		const file = photo();
		const single = await inspect(file, {'query:files.alternate_instances': {instances: [file], total_count: 1}});
		await click(button(/Instances/));
		await waitFor(() => single.view.text().includes('No alternate instances found'), 'the empty state');
	});

	test('more shows the content identity and the copy count', async () => {
		const {view} = await inspect({
			...photo(),
			alternate_paths: [{Physical: {device_slug: 'homelab', path: '/data/photos/beach.jpg'}}]
		});
		await click(button(/More/));
		const text = view.text();
		expect(text).toContain('Content Hashabcdef0123456789...');
		expect(text).toContain('Integrity Hashffee...');
		expect(text).toContain('Entry KindFile');
		expect(text).toContain('Instances2');
	});
});

describe('cloud files', () => {
	test('open in browser asks the daemon for the web link and opens it', async () => {
		const openLink = mock((_url: string) => {});
		const file = cloudCopy();
		const {daemon} = await inspect(
			file,
			{'query:files.cloud_web_link': {url: 'https://drive.example/file/1'}},
			fakePlatform({openLink})
		);
		await click(button('Open in browser'));
		expect(daemon.callsTo('query:files.cloud_web_link')).toEqual([{path: file.wing_path}]);
		expect(openLink.mock.calls).toEqual([['https://drive.example/file/1']]);
	});

	test('nothing opens when the service has no web link', async () => {
		const openLink = mock((_url: string) => {});
		await inspect(cloudCopy(), {'query:files.cloud_web_link': {url: null}}, fakePlatform({openLink}));
		await click(button('Open in browser'));
		expect(openLink).not.toHaveBeenCalled();
	});
});

describe('offline location recovery', () => {
	test('the inspector saves the location policy and checks on demand without starting sync', async () => {
		const {LocationServices} = await import('./LocationServices');
		const settings = {
			watcher_enabled: true,
			recovery_enabled: true,
			interval_secs: 3600,
			offline_secs: 60,
			debounce_ms: 150
		};
		const daemon = fakeDaemon({
			'query:locations.getServiceSettings': {settings, service_enabled: true, watching: true, pruned: 8, scanned: 2, status: 'completed'},
			'query:cloud_sync.list': [],
			'action:locations.updateServiceSettings.input': {},
			'action:locations.triggerStaleDetection.input': {job_id: 'job-id'}
		});
		const view = await mount(<LocationServices location={{id: 'loc', wing_path: {Physical: {device_slug: 'test', path: '/test'}}}} />, {daemon});
		await waitFor(() => view.text().includes('80%'));
		expect(view.text()).toContain('Watching for changes');
		await click(view.host.querySelectorAll('input[type=checkbox]')[1]!);
		expect(daemon.callsTo('action:locations.updateServiceSettings.input')).toEqual([
			{location_id: 'loc', settings: {...settings, recovery_enabled: false}}
		]);
		await click(button('Check for missed changes'));
		expect(daemon.callsTo('action:locations.triggerStaleDetection.input')).toEqual([{location_id: 'loc'}]);
		expect(daemon.callsTo('action:cloud_sync.run.input')).toEqual([]);
	});
});

test('the location inspector sets and clears the storage class without touching other settings', async () => {
	const {LocationInspector} = await import('./LocationInspector');
	const {MemoryRouter} = await import('react-router');
	const {locationFixture} = await import('../../../__tests__/fixtures');
	const location = locationFixture({logical_class: 'Cold'});
	const daemon = fakeDaemon({
		'action:locations.set_class.input': {id: location.id, logical_class: 'Hot'}
	});
	const view = await mount(
		<MemoryRouter>
			<LocationInspector location={location} />
		</MemoryRouter>,
		{daemon}
	);
	const group = () =>
		view.host.querySelector('fieldset[aria-label="Storage class"]')!;
	const option = (label: string) =>
		[...group().querySelectorAll('button')].find((b) =>
			b.textContent?.startsWith(label)
		)!;
	const pressed = () =>
		[...group().querySelectorAll('button[aria-pressed=true]')].map(
			(b) => b.textContent
		);
	expect(pressed()).toEqual([
		'ColdKept, rarely opened. Fits slow or detached storage'
	]);

	// The class it already has is not sent again.
	await click(option('Cold'));
	await click(option('Hot'));
	await waitFor(
		() => daemon.callsTo('action:locations.set_class.input').length === 1
	);
	await click(option('Not set'));
	await waitFor(
		() => daemon.callsTo('action:locations.set_class.input').length === 2
	);
	expect(daemon.callsTo('action:locations.set_class.input')).toEqual([
		{id: location.id, logical_class: 'Hot'},
		{id: location.id, logical_class: null}
	]);
	expect(daemon.callsTo('action:locations.update.input')).toEqual([]);
});

test('location inspector uses the host and timestamps and saves real indexing options', async () => {
	const {locationFixture} = await import('../../../__tests__/fixtures');
	const {LocationInspector} = await import('./LocationInspector');
	const indexer = {
		no_git: true,
		no_hidden: false,
		no_system_files: true,
		no_dev_dirs: true,
		gitignore: true,
		only_images: false
	};
	const daemon = fakeDaemon({
		'query:config.library.get': {indexer},
		'action:locations.update.input': {id: 'location-documents'}
	});
	const location = locationFixture({
		index_mode: 'Shallow',
		job_policies: {},
		scan_state: {Scanning: {progress: 0}}
	});
	const {MemoryRouter} = await import('react-router');
	const view = await mount(
		<MemoryRouter>
			<LocationInspector location={location} />
		</MemoryRouter>,
		{daemon}
	);
	const tab = (title: string) =>
		click(view.host.querySelector(`[title="${title}"]`)!);
	expect(view.text()).toContain('Indexing…');
	await tab('Devices');
	expect(view.text()).toContain('laptop');
	expect(view.text()).not.toContain('MacBook Pro');
	await tab('Activity');
	expect(view.text()).toContain('2026');
	expect(view.text()).not.toContain('12,456');
	await tab('Indexing');
	await waitFor(
		() => view.host.querySelectorAll('input[type=checkbox]').length === 6
	);
	const modes = view.host.querySelectorAll('button[aria-pressed]');
	expect(modes[0]?.getAttribute('aria-pressed')).toBe('true');
	await click(modes[2]!);
	await waitFor(
		() => daemon.callsTo('action:locations.update.input').length === 1
	);
	expect(daemon.callsTo('action:locations.update.input')[0]).toMatchObject({
		id: location.id,
		index_mode: 'Deep'
	});
	await click(view.host.querySelectorAll('input[type=checkbox]')[1]!);
	expect(daemon.callsTo('action:locations.update.input')[1]).toMatchObject({
		job_policies: {indexing: {...indexer, no_git: false}}
	});
});
