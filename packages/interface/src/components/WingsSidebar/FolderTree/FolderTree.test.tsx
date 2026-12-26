import {GlobalRegistrator} from '@happy-dom/global-registrator';
import {afterEach, expect, jest, mock, test} from 'bun:test';

if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register();
(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let current = '/';
const navigate = mock((url: string) => { current = url; });
const openTab = mock(() => {});
const toggled = mock(() => {});
const collapsedGroups = new Set<string>();
const rootFolders = ['/Alpha', '/Beta.v2'];
const refetch = mock(async () => {});
const path = (name: string) => ({Physical: {path: name, device_slug: 'local'}});
mock.module('@wingdrive/ts-client', () => ({
	useSidebarStore: () => ({collapsedGroups, toggleGroup: toggled}),
	useNormalizedQuery: ({enabled, pathScope}: {enabled: boolean; pathScope: ReturnType<typeof path>}) => {
		const names = pathScope.Physical.path === '/' ? rootFolders : [];
		return {data: enabled ? {files: names.map(name => ({kind: 'Directory', wing_path: path(name)}))} : undefined, refetch};
	}
}));
mock.module('@tanstack/react-query', () => ({useQuery: () => ({data: undefined})}));
mock.module('react-router', () => ({
	useSearchParams: () => [new URLSearchParams({path: JSON.stringify(path(current))})]
}));
mock.module('../../../contexts/PlatformContext', () => ({usePlatform: () => ({})}));
mock.module('../../../routes/explorer/context', () => ({useExplorer: () => ({viewSettings: {showHiddenFiles: false}})}));
mock.module('../../../routes/explorer/OpenFileProvider', () => ({useOpenInNewTabAction: () => openTab}));
mock.module('../../TabManager/useSidebarNavigate', () => ({useSidebarNavigate: () => navigate}));
mock.module('../../TabManager/LaunchRequestSync', () => ({explorerUrlForDirectory: (name: string) => name}));
mock.module('../GroupHeader', () => ({
	GroupHeader: ({actions, onToggle}: {actions: React.ReactNode; onToggle: () => void}) =>
		<header><button onClick={onToggle}>Toggle</button>{actions}</header>
}));

const {act} = await import('react');
const {createRoot} = await import('react-dom/client');
const {i18n} = await import('../../../i18n');
const {FolderTree} = await import('./FolderTree');
const host = document.body.appendChild(document.createElement('div'));
const root = createRoot(host);
const rows = () => [...host.querySelectorAll<HTMLElement>('[role="treeitem"]')];
const render = () => act(async () => root.render(<FolderTree />));
async function key(key: string) {
	const event = new KeyboardEvent('keydown', {key, bubbles: true, cancelable: true});
	await act(async () => { document.activeElement?.dispatchEvent(event); });
	expect(event.defaultPrevented).toBe(true);
}
afterEach(async () => {
	await act(async () => root.render(null));
	current = '/';
	navigate.mockClear();
	refetch.mockClear();
	rootFolders.splice(2);
	jest.useRealTimers();
});

for (const [locale, title, computer, expand, collapse] of [
	['en', 'Folders', 'Computer', 'Expand', 'Collapse'],
	['pt', 'Pastas', 'Computador', 'Expandir', 'Recolher']
]) {
	test(`keyboard moves focus independently of navigation and selection in ${locale}`, async () => {
		await i18n.changeLanguage(locale);
		await render();
		expect(host.querySelector('[role="tree"]')?.getAttribute('aria-label')).toBe(title);
		const first = rows()[0];
		expect(first.tabIndex).toBe(0);
		expect(first.getAttribute('aria-label')).toBe(computer);
		expect(first.querySelector('button')?.getAttribute('aria-label')).toBe(expand);
		first.focus();
		await key('ArrowRight');
		expect(first.querySelector('button')?.getAttribute('aria-label')).toBe(collapse);
		expect(rows().map(row => row.getAttribute('aria-label'))).toEqual([computer, 'Alpha', 'Beta.v2']);
		await key('ArrowRight');
		expect(document.activeElement).toBe(rows()[1]);
		await key('ArrowDown');
		await key('ArrowDown');
		expect(document.activeElement).toBe(rows()[2]);
		await key('ArrowUp');
		expect(document.activeElement).toBe(rows()[1]);
		await key('Home');
		expect(document.activeElement).toBe(first);
		await key('End');
		expect(navigate).not.toHaveBeenCalled();
		await key('Enter');
		expect(navigate).toHaveBeenCalledWith('/Beta.v2');
		await render();
		expect(rows().map(row => row.getAttribute('aria-selected'))).toEqual(['false', 'false', 'true']);
		await key('ArrowLeft');
		expect(document.activeElement).toBe(first);
		await key('ArrowLeft');
		expect(rows()).toHaveLength(1);
		expect(first.getAttribute('aria-expanded')).toBe('false');
		await key(' ');
		expect(current).toBe('/');
	});
}

test('header actions, pointer navigation and opening in another tab keep their own targets', async () => {
	await i18n.changeLanguage('en');
	current = '/Alpha';
	await render();
	const click = async (selector: string) => act(async () => host.querySelector<HTMLElement>(selector)!.click());
	await click('[aria-label="Collapse all folders"]');
	expect(rows()).toHaveLength(1);
	await click('[aria-label="Expand visible folders"]');
	expect(rows()).toHaveLength(3);
	await click('[title="/Alpha"] button');
	expect(rows()[1].hasAttribute('aria-expanded')).toBe(false);
	expect(navigate).not.toHaveBeenCalled();
	await click('[title="/Beta.v2"]');
	expect(current).toBe('/Beta.v2');
	host.querySelector('[title="/Alpha"]')!.dispatchEvent(new MouseEvent('auxclick', {button: 1, bubbles: true}));
	expect(openTab).toHaveBeenCalledWith('/Alpha', 'Alpha');
	await click('header button');
	expect(toggled).toHaveBeenCalledWith('folder-tree');
});

test('a folder the listing does not have yet is asked for until it appears', async () => {
	jest.useFakeTimers();
	current = '/New/inside';
	await render();
	expect(rows().some(row => row.getAttribute('aria-label') === 'New')).toBe(false);
	const wait = (ms: number) => act(async () => { jest.advanceTimersByTime(ms); });
	await wait(2_500);
	expect(refetch).toHaveBeenCalledTimes(2);

	rootFolders.push('/New');
	await render();
	expect(rows().some(row => row.getAttribute('aria-label') === 'New')).toBe(true);
	refetch.mockClear();
	await render();
	expect(host.querySelector('[title="/New"]')).not.toBeNull();
});

test('a folder that never appears stops the reads, and a listed one starts none', async () => {
	jest.useFakeTimers();
	const wait = (ms: number) => act(async () => { jest.advanceTimersByTime(ms); });
	current = '/.hidden';
	await render();
	await wait(120_000);
	expect(refetch).toHaveBeenCalledTimes(16);

	refetch.mockClear();
	current = '/Alpha';
	await render();
	await wait(60_000);
	expect(refetch).not.toHaveBeenCalled();
});
