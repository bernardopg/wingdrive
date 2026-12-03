import {afterEach, expect, mock, test} from 'bun:test';
import {Children, isValidElement, useState, type ReactNode} from 'react';
import {act, button, cleanup, click, fakePlatform, fileFixture, mount, waitFor, waitForText} from '../../__tests__/harness';
import type {Platform} from '../../contexts/PlatformContext';

const loadPly = mock((_url: string) => {});
const addSplatScene = mock(async (_url: string) => {});
const start = mock(() => {});
const dispose = mock(() => {});
mock.module('@react-three/fiber', () => ({Canvas: ({children}: {children: ReactNode}) => (
	<div aria-label="Mesh canvas">{Children.toArray(children).filter(child => isValidElement(child) && typeof child.type !== 'string')}</div>
)}));
mock.module('@react-three/drei', () => ({OrbitControls: () => null, PerspectiveCamera: () => null}));
mock.module('three/examples/jsm/loaders/PLYLoader.js', () => ({
	PLYLoader: class {load = loadPly;}
}));
mock.module('@mkkellogg/gaussian-splats-3d', () => ({
	SceneFormat: {Ply: 'ply'},
	Viewer: class {addSplatScene = addSplatScene; start = start; dispose = dispose;}
}));

const {MeshViewer, MeshViewerUI} = await import('./MeshViewer');
const mesh = fileFixture({
	name: 'scan', extension: 'ply', content_kind: 'mesh',
	wing_path: {Physical: {device_slug: 'laptop', path: '/home/user/Documents/scan.ply'}}
});
const realFetch = globalThis.fetch;
const originalError = console.error;
afterEach(() => {
	cleanup();
	globalThis.fetch = realFetch;
	console.error = originalError;
	for (const fn of [loadPly, addSplatScene, start, dispose]) fn.mockReset();
});

test('streams a local mesh before handing its readable URL to the PLY loader', async () => {
	const url = 'http://media.test/scan.ply';
	const getMediaSrc = mock<NonNullable<Platform['getMediaSrc']>>(async () => url);
	const fetchBytes = mock<typeof fetch>(async input => {
		if (String(input) !== url) throw new Error('the asset protocol cannot be fetched');
		return new Response('ply\nformat ascii 1.0\nelement vertex 3\nend_header\n');
	});
	globalThis.fetch = fetchBytes;
	const view = await mount(<MeshViewer file={mesh} autoRotate={false} />, {
		platform: fakePlatform({getMediaSrc, convertFileSrc: () => 'asset://localhost/scan.ply'})
	});
	await waitFor(() => loadPly.mock.calls.length > 0, 'the PLY load');
	expect(getMediaSrc).toHaveBeenCalledWith('/home/user/Documents/scan.ply');
	expect(fetchBytes).toHaveBeenCalledWith(url, expect.objectContaining({signal: expect.any(AbortSignal)}));
	expect(loadPly).toHaveBeenCalledWith(url, expect.any(Function), undefined, expect.any(Function));
	expect(view.host.querySelector('[aria-label="Mesh canvas"]')).toBeTruthy();
}, 15_000);

test('opens a precomputed splat and releases its renderer on unmount', async () => {
	const onSplatLoaded = mock(() => {});
	const fetchBytes = mock<typeof fetch>(async () => {throw new Error('unexpected fetch');});
	globalThis.fetch = fetchBytes;
	const view = await mount(<MeshViewer file={mesh} splatUrl="/sidecars/scan.ply" onSplatLoaded={onSplatLoaded} autoRotate={false} />);
	await waitFor(() => onSplatLoaded.mock.calls.length, 'the splat ready callback');
	expect(addSplatScene).toHaveBeenCalledWith('/sidecars/scan.ply', expect.objectContaining({format: 'ply'}));
	expect(start).toHaveBeenCalledTimes(1);
	expect(fetchBytes).not.toHaveBeenCalled();
	view.unmount();
	expect(dispose).toHaveBeenCalledTimes(1);
}, 15_000);

test('falls back to the mesh renderer when the splat renderer rejects a sidecar', async () => {
	addSplatScene.mockRejectedValueOnce(new Error('splat format unavailable'));
	const errors = mock(() => {});
	console.error = errors;
	await mount(<MeshViewer file={mesh} splatUrl="/sidecars/scan.ply" autoRotate={false} />);
	await waitFor(() => loadPly.mock.calls.length, 'the fallback renderer');
	expect(errors).toHaveBeenCalledWith('[GaussianSplatViewer] Error:', expect.any(Error));
	expect(loadPly).toHaveBeenCalledWith('/sidecars/scan.ply', expect.any(Function), undefined, expect.any(Function));
	expect(start).not.toHaveBeenCalled();
}, 15_000);

test('applies splat controls and shows mesh instructions when Gaussian controls are unavailable', async () => {
	const reset = mock(() => {});
	function Controls({splat}: {splat: boolean}) {
		const [playing, setPlaying] = useState(false);
		const [amount, setAmount] = useState(0.25);
		const [speed, setSpeed] = useState(0.5);
		const [distance, setDistance] = useState(0.75);
		return <MeshViewerUI
			autoRotate={playing} setAutoRotate={setPlaying}
			swayAmount={amount} setSwayAmount={setAmount} swaySpeed={speed} setSwaySpeed={setSpeed}
			cameraDistance={distance} setCameraDistance={setDistance}
			isGaussianSplat={splat} onResetFocalPoint={reset}
		/>;
	}
	const view = await mount(<Controls splat />);
	await click(button('Play'));
	expect(button('Pause')).toBeTruthy();
	await click(button('Reset focal point'));
	expect(reset).toHaveBeenCalledTimes(1);
	await click(button('Settings'));
	const sliders = view.host.querySelectorAll<HTMLInputElement>('input[type=range]');
	expect(sliders).toHaveLength(3);
	const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
	for (const [index, value] of ['0.35', '1.10', '0.95'].entries()) {
		await act(async () => {
			const slider = sliders[index]!;
			setValue.call(slider, value);
			slider.dispatchEvent(new Event('input', {bubbles: true}));
		});
		expect(view.text()).toContain(value);
	}
	await view.rerender(<Controls splat={false} />);
	await waitForText('Left drag: Rotate');
	expect(view.host.querySelectorAll('input')).toHaveLength(0);
}, 15_000);
