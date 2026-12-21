import {GlobalRegistrator} from '@happy-dom/global-registrator';
import {beforeEach, expect, mock, test} from 'bun:test';

if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register();
(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

type Drive = {device: string; label: string | null; file_system: string; size: number; removable: boolean};

let drives: Drive[] = [];
const refetch = mock(async () => {});
const calls: Array<[string, unknown]> = [];
let mountResult: () => Promise<unknown> = async () => ({device: '/dev/sdc1', mount_point: '/run/media/ana/PHOTOS'});
let ejectResult: () => Promise<unknown> = async () => ({success: true, message: null});
const navigated: string[] = [];
const toasts: Array<[string, string]> = [];
const handlers: Record<string, (event: unknown) => void> = {};

mock.module('../../contexts/WingDriveContext', () => ({
	useLibraryQuery: () => ({data: undefined}),
	useCoreQuery: ({type}: {type: string}) =>
		type === 'volumes.drives' ? {data: {drives, auto_mount_removable: true}, refetch} : {data: undefined},
	useCoreMutation: (type: string) => ({
		mutateAsync: async (input: unknown) => {
			calls.push([type, input]);
			return mountResult();
		}
	}),
	useLibraryMutation: (type: string) => ({
		mutateAsync: async (input: unknown) => {
			calls.push([type, input]);
			return ejectResult();
		}
	})
}));
mock.module('../../hooks/useEvent', () => ({
	useEvent: (type: string, handler: (event: unknown) => void) => {
		handlers[type] = handler;
	}
}));
mock.module('../TabManager/useSidebarNavigate', () => ({
	useSidebarNavigate: () => (to: string) => navigated.push(to)
}));
const primitives = await import('@wingdrive/primitives');
mock.module('@wingdrive/primitives', () => ({
	...primitives,
	toast: {
		success: (message: string) => toasts.push(['success', message]),
		error: (message: string) => toasts.push(['error', message])
	}
}));

const {act} = await import('react');
const {createRoot} = await import('react-dom/client');
const {i18n} = await import('../../i18n');
const {DrivesSection, driveName} = await import('./DrivesSection');
const {canEject, useEjectVolume} = await import('./hooks/useVolumeContextMenu');
const {formatBytes} = await import('../../routes/explorer/utils');

const stick: Drive = {device: '/dev/sdc1', label: 'PHOTOS', file_system: 'exfat', size: 30_000_000_000, removable: true};
const windows: Drive = {device: '/dev/nvme0n1p2', label: null, file_system: 'ntfs', size: 512_000_000_000, removable: false};

async function render(node: React.ReactNode) {
	await i18n.changeLanguage('en');
	const host = document.createElement('div');
	document.body.appendChild(host);
	const root = createRoot(host);
	await act(async () => root.render(node));
	return {host, unmount: () => act(() => root.unmount())};
}

beforeEach(() => {
	drives = [];
	calls.length = 0;
	navigated.length = 0;
	toasts.length = 0;
	refetch.mockClear();
	document.body.innerHTML = '';
	mountResult = async () => ({device: '/dev/sdc1', mount_point: '/run/media/ana/PHOTOS'});
	ejectResult = async () => ({success: true, message: null});
});

test('nothing shows while every drive is mounted', async () => {
	const {host, unmount} = await render(<DrivesSection />);
	expect(host.textContent).toBe('');
	unmount();
});

test('unmounted drives are listed by label or size, and a click mounts and opens one', async () => {
	drives = [stick, windows];
	const {host, unmount} = await render(<DrivesSection />);
	const buttons = [...host.querySelectorAll('button')];
	expect(buttons.map(b => b.textContent)).toEqual(['PHOTOS', `${formatBytes(windows.size)} Volume`]);
	expect(buttons[1].title).toContain('/dev/nvme0n1p2 · ntfs');

	await act(async () => buttons[0].click());
	expect(calls).toEqual([['volumes.mount', {device: '/dev/sdc1'}]]);
	expect(navigated).toHaveLength(1);
	expect(decodeURIComponent(navigated[0])).toContain('/run/media/ana/PHOTOS');
	expect(refetch).toHaveBeenCalled();
	unmount();
});

test('a failed mount says why and opens nothing', async () => {
	drives = [windows];
	mountResult = async () => {
		throw new Error('Not authorized to perform operation');
	};
	const {host, unmount} = await render(<DrivesSection />);
	await act(async () => host.querySelector('button')!.click());
	expect(navigated).toEqual([]);
	expect(toasts).toEqual([
		['error', `Could not mount ${formatBytes(windows.size)} Volume: Error: Not authorized to perform operation`]
	]);
	unmount();
});

test('the list refetches when the daemon announces a drive change', async () => {
	drives = [stick];
	const {unmount} = await render(<DrivesSection />);
	refetch.mockClear();
	act(() => handlers.DrivesChanged?.({DrivesChanged: {unmounted: 0}}));
	expect(refetch).toHaveBeenCalledTimes(1);
	unmount();
});

test('a drive without a label is named by its size', () => {
	expect(driveName({...stick, label: '  '}, (size) => `${size} Volume`)).toBe(
		`${formatBytes(stick.size)} Volume`
	);
});

function volume(overrides: Record<string, unknown> = {}) {
	return {
		id: 'v1',
		fingerprint: 'fp',
		name: 'PHOTOS',
		display_name: null,
		mount_point: '/run/media/ana/PHOTOS',
		mount_type: 'External',
		is_mounted: true,
		...overrides
	} as never;
}

test('only mounted external volumes offer Eject', () => {
	expect(canEject(volume())).toBe(true);
	expect(canEject(volume({mount_type: 'System'}))).toBe(false);
	expect(canEject(volume({is_mounted: false}))).toBe(false);
	expect(canEject(volume({mount_type: 'Network'}))).toBe(false);
});

function EjectButton({target}: {target: unknown}) {
	const eject = useEjectVolume();
	return <button type="button" onClick={() => void eject(target as never)}>eject</button>;
}

test('ejecting says the drive can be removed, or why it could not be ejected', async () => {
	const {host, unmount} = await render(<EjectButton target={volume()} />);
	await act(async () => host.querySelector('button')!.click());
	expect(calls).toEqual([['volumes.eject', {fingerprint: 'fp'}]]);
	expect(toasts).toEqual([['success', 'PHOTOS can be removed']]);

	toasts.length = 0;
	ejectResult = async () => ({success: false, message: 'target is busy'});
	await act(async () => host.querySelector('button')!.click());
	expect(toasts).toEqual([['error', 'Could not eject PHOTOS: target is busy']]);
	unmount();
});
