/**
 * Mounts the whole application shell with the production routes, as `Shell` does
 * once the daemon is connected: sidebar, top bar, tabs and the route content.
 * Only the daemon client is the fake from `harness.tsx`.
 */
import type {Wing, WingLayout} from '@wingdrive/ts-client';
import {fakeDaemon, fakeLayout, fakePlatform, mount, settle, type Answer, type FakeDaemon, type Mounted} from './harness';
import {deviceFixture, libraryFixture, locationFixture, volumeFixture} from './fixtures';
import type {Platform} from '../contexts/PlatformContext';

const {Dialogs, Toaster, TooltipProvider} = await import('@wingdrive/primitives');
const {DndProvider} = await import('../components/DndProvider');
const {TabManagerProvider} = await import('../components/TabManager/TabManagerContext');
const {TabView} = await import('../components/TabManager/TabView');
const {explorerRoutes} = await import('../router');

export const homeWing: Wing = {
	id: 'wing-home',
	name: 'Home',
	icon: 'Planet',
	color: '#3B82F6',
	order: 0,
	created_at: '2026-01-01T00:00:00Z',
	updated_at: '2026-01-01T00:00:00Z'
};

const item = (id: string, item_type: WingLayout['wing_items'][number]['item_type'], order: number, group_id: string | null = null) => ({
	id,
	wing_id: homeWing.id,
	group_id,
	item_type,
	order,
	created_at: '2026-01-01T00:00:00Z'
});

/** The layout a new library starts with: the fixed items plus locations, devices and tags groups. */
export function wingLayoutFixture(): WingLayout {
	const group = (id: string, name: string, group_type: WingLayout['groups'][number]['group']['group_type'], order: number) => ({
		group: {
			id,
			wing_id: homeWing.id,
			name,
			group_type,
			is_collapsed: false,
			order,
			created_at: '2026-01-01T00:00:00Z'
		},
		items: []
	});
	return {
		id: homeWing.id,
		wing: homeWing,
		wing_items: [
			item('item-overview', 'Overview', 0),
			item('item-recents', 'Recents', 1),
			item('item-favorites', 'Favorites', 2),
			item('item-kinds', 'FileKinds', 3)
		],
		groups: [
			group('group-locations', 'Locations', 'Locations', 0),
			group('group-devices', 'Devices', 'Devices', 1),
			group('group-tags', 'Tags', 'Tags', 2)
		]
	} as WingLayout;
}

/** Answers for the queries the shell makes on every route. A test adds or replaces its own. */
export function shellAnswers(): Record<string, Answer> {
	return {
		'query:jobs.list': {jobs: []},
		'query:jobs.remote.all_devices': {jobs_by_device: {}},
		'query:libraries.info': libraryFixture(),
		'query:libraries.list': [{id: 'library-1', name: 'Home', path: '/home/user/.wingdrive/libraries/Home.winglibrary'}],
		'query:locations.list': {locations: [locationFixture()]},
		'query:devices.list': [deviceFixture()],
		'query:volumes.list': {volumes: [volumeFixture()]},
		'query:wings.list': {wings: [homeWing]},
		'query:wings.get_layout': wingLayoutFixture(),
		'query:tags.search': {tags: []},
		'query:network.pair.status': {sessions: []},
		'query:sync.activity': {peers: [], currentState: 'Ready'},
		'query:files.templates': {templates: []},
		'query:files.vcs_status': {entries: []}
	};
}

export interface AppOptions {
	/** Route the first tab opens at, e.g. `/trash`. Defaults to the overview. */
	url?: string;
	answers?: Record<string, Answer>;
	platform?: Partial<Platform>;
}

export interface MountedApp extends Mounted {
	daemon: FakeDaemon;
	/** Path and query of the active tab. */
	url(): string;
}

export async function mountApp(options: AppOptions = {}): Promise<MountedApp> {
	const restoreLayout = fakeLayout();
	localStorage.clear();
	window.history.replaceState(null, '', options.url ?? '/');
	const daemon = fakeDaemon({...shellAnswers(), ...options.answers});
	let router: {state: {location: {pathname: string; search: string}}} | undefined;
	const {useTabManager} = await import('../components/TabManager/useTabManager');
	function Probe() {
		router = useTabManager().router as unknown as typeof router;
		return null;
	}
	const view = await mount(
		<TooltipProvider>
			<TabManagerProvider routes={explorerRoutes}>
				<Probe />
				<DndProvider>
					<TabView />
				</DndProvider>
			</TabManagerProvider>
			<Dialogs />
			<Toaster />
		</TooltipProvider>,
		{daemon, platform: fakePlatform(options.platform)}
	);
	await settle(6);
	const unmount = view.unmount;
	return {
		...view,
		daemon,
		url: () => `${router!.state.location.pathname}${router!.state.location.search}`,
		unmount: () => {
			unmount();
			restoreLayout();
		}
	};
}

const {targetToUrl} = await import('../routes/explorer/context');

/** The URL of a folder in the explorer, for `mountApp({url})`. */
export function explorerUrl(path: import('@wingdrive/ts-client').WingPath): string {
	return targetToUrl({type: 'path', path});
}
