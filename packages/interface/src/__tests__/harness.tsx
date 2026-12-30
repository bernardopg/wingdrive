/**
 * Shared harness for component tests: a DOM, a fake daemon client behind the real
 * providers, and small helpers to mount, wait and interact.
 *
 * The hooks from `@wingdrive/ts-client` run unmodified. Only the client is replaced, so
 * a test states what the daemon answers per wire method and reads back what the
 * component sent. The only module replaced is the file-type icon map, which needs
 * Vite's `import.meta.glob`.
 */
import {GlobalRegistrator} from '@happy-dom/global-registrator';

if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register({url: 'http://localhost/'});
(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

// The type checker covers this file but has no types for `bun:test` (see tsconfig.json).
const bunTest: string = 'bun:test';
const {mock} = (await import(bunTest)) as {mock: {module(specifier: string, factory: () => unknown): void}};
mock.module('@wingdrive/assets/svgs/ext/Extras/urls', () => ({beardedIconUrls: {}}));

import type {File, MediaFormatsOutput, WingDriveClient} from '@wingdrive/ts-client';
import type {ReactElement, ReactNode} from 'react';
import type {Platform} from '../contexts/PlatformContext';
import type {ServerContextValue} from '../contexts/ServerContext';

// happy-dom rejects a cancelled Web Animation as an unhandled error, and nothing a test
// asserts depends on a transition's intermediate frames.
const {MotionGlobalConfig} = await import('framer-motion');
MotionGlobalConfig.skipAnimations = true;
delete (Element.prototype as {animate?: unknown}).animate;

const {act} = await import('react');
const {createRoot} = await import('react-dom/client');
const {SubscriptionManager} = await import('@wingdrive/ts-client');
const {WingDriveProvider, queryClient} = await import('@wingdrive/ts-client/hooks');
const {PlatformProvider} = await import('../contexts/PlatformContext');
const {ServerContext} = await import('../contexts/ServerContext');
const {i18n} = await import('../i18n');
const {dialogManager, toast} = await import('@wingdrive/primitives');

queryClient.setDefaultOptions({queries: {retry: false, gcTime: 0}, mutations: {retry: false}});

/** What the fake daemon answers for one wire method: a value, or a function of the input. */
export type Answer = unknown | ((input: unknown) => unknown | Promise<unknown>);

export interface Call {
	method: string;
	input: unknown;
}

export interface FakeDaemon {
	client: WingDriveClient;
	/** Every request the components sent, in order. */
	calls: Call[];
	/** Requests to one wire method, e.g. `action:tags.apply.input`. */
	callsTo(method: string): unknown[];
	/** Replace or add an answer after creation. */
	answer(method: string, answer: Answer): void;
	/** Deliver an event as the browser gets it: the real filter decides which listeners see it. */
	emit(event: unknown): void;
	/** Fire a client event such as `library-changed`. */
	fire(name: string, ...args: unknown[]): void;
}

/**
 * A daemon client that answers from a table keyed by wire method
 * (`query:files.by_id`, `action:tags.apply.input`). A method without an answer rejects,
 * which a component sees as a failed request.
 */
export function fakeDaemon(answers: Record<string, Answer> = {}, libraryId: string | null = 'library-1'): FakeDaemon {
	const table = new Map(Object.entries(answers));
	const calls: Call[] = [];
	const listeners = new Map<string, Set<(...args: unknown[]) => void>>();
	const subscribers = new Set<(event: unknown) => void>();
	const subscribe = async (callback: (event: any) => void) => {
		subscribers.add(callback);
		return () => void subscribers.delete(callback);
	};
	const subscriptions = new SubscriptionManager({sendRequest: async () => ({}), subscribe});
	let currentLibrary = libraryId;

	const client = {
		execute: async (method: string, input: unknown) => {
			calls.push({method, input});
			if (!table.has(method)) throw new Error(`no answer for ${method}`);
			const answer = table.get(method);
			return typeof answer === 'function' ? await (answer as (i: unknown) => unknown)(input) : answer;
		},
		getCurrentLibraryId: () => currentLibrary,
		setCurrentLibrary: (id: string | null) => {
			currentLibrary = id;
		},
		clearCurrentLibrary: () => {
			currentLibrary = null;
		},
		switchToLibrary: async (id: string) => {
			currentLibrary = id;
			for (const listener of listeners.get('library-changed') ?? []) listener(id);
		},
		on: (name: string, listener: (...args: unknown[]) => void) => {
			if (!listeners.has(name)) listeners.set(name, new Set());
			listeners.get(name)!.add(listener);
		},
		off: (name: string, listener: (...args: unknown[]) => void) => {
			listeners.get(name)?.delete(listener);
		},
		subscribe,
		subscribeFiltered: subscriptions.subscribe.bind(subscriptions)
	};

	return {
		client: client as unknown as WingDriveClient,
		calls,
		callsTo: method => calls.filter(call => call.method === method).map(call => call.input),
		answer: (method, answer) => void table.set(method, answer),
		emit: event => {
			for (const subscriber of subscribers) subscriber(event);
		},
		fire: (name, ...args) => {
			for (const listener of listeners.get(name) ?? []) listener(...args);
		}
	};
}

/**
 * A platform where every capability a test did not name is absent, as on the web host.
 * Reading a capability that is absent yields `undefined`, never a throw.
 */
export function fakePlatform(overrides: Partial<Platform> = {}): Platform {
	return {platform: 'tauri', ...overrides} as Platform;
}

export const fakeServer: ServerContextValue = {
	serverUrl: 'http://127.0.0.1:9420',
	libraryId: 'library-1',
	isReady: true,
	buildSidecarUrl: (contentUuid, {kind, variant, format}) =>
		`http://127.0.0.1:9420/sidecar/library-1/${contentUuid}/${kind}/${variant}.${format}`,
	buildThumbUrl: (physicalPath, size) =>
		`http://127.0.0.1:9420/thumb?path=${encodeURIComponent(physicalPath)}&size=${size}`
};

export interface Mounted {
	host: HTMLElement;
	/** Text of the mounted tree plus anything portalled to `document.body`. */
	text(): string;
	rerender(element: ReactElement): Promise<void>;
	unmount(): void;
}

export interface MountOptions {
	daemon?: FakeDaemon;
	platform?: Platform;
	server?: ServerContextValue | null;
	/** Extra providers, innermost. */
	wrap?: (children: ReactNode) => ReactElement;
	language?: string;
}

const mounted: Mounted[] = [];

/** Mount inside the real client, platform and server providers. */
export async function mount(element: ReactElement, options: MountOptions = {}): Promise<Mounted> {
	await i18n.changeLanguage(options.language ?? 'en');
	const daemon = options.daemon ?? fakeDaemon();
	const platform = options.platform ?? fakePlatform();
	const server = options.server === undefined ? fakeServer : options.server;
	const host = document.createElement('div');
	document.body.appendChild(host);
	const root = createRoot(host);
	const tree = (child: ReactElement) => (
		<WingDriveProvider client={daemon.client}>
			<PlatformProvider platform={platform}>
				<ServerContext.Provider value={server}>
					{options.wrap ? options.wrap(child) : child}
				</ServerContext.Provider>
			</PlatformProvider>
		</WingDriveProvider>
	);
	await act(async () => {
		root.render(tree(element));
	});
	await settle();
	let live = true;
	const handle: Mounted = {
		host,
		text: () => document.body.textContent ?? '',
		rerender: async next => {
			await act(async () => {
				root.render(tree(next));
			});
			await settle();
		},
		unmount: () => {
			if (!live) return;
			live = false;
			act(() => root.unmount());
			host.remove();
		}
	};
	mounted.push(handle);
	return handle;
}

/** Unmount everything and drop cached queries. Call from `afterEach`. */
export function cleanup() {
	while (mounted.length) mounted.pop()!.unmount();
	// Dialogs and toasts live in module state, outside any React tree.
	for (const [id] of dialogManager.getComponents()) {
		// The manager only removes a dialog that is closed.
		dialogManager.setState(id, {open: false});
		dialogManager.remove(id);
	}
	(toast as {dismiss?: () => void}).dismiss?.();
	queryClient.clear();
	document.body.innerHTML = '';
}

/** Let pending promises, query results and effects land. */
export async function settle(rounds = 3) {
	for (let i = 0; i < rounds; i++) {
		await act(async () => {
			await new Promise(resolve => setTimeout(resolve, 0));
		});
	}
}

/** Wait until `check` returns a truthy value, then return it. */
export async function waitFor<T>(check: () => T, what = 'condition', timeoutMs = 2000): Promise<NonNullable<T>> {
	const deadline = Date.now() + timeoutMs;
	for (;;) {
		const value = check();
		if (value) return value as NonNullable<T>;
		if (Date.now() > deadline) {
			throw new Error(`timed out waiting for ${what}. Page text: ${(document.body.textContent ?? '').slice(0, 600)}`);
		}
		await act(async () => {
			await new Promise(resolve => setTimeout(resolve, 10));
		});
	}
}

export function waitForText(text: string) {
	return waitFor(() => (document.body.textContent ?? '').includes(text), `text "${text}"`);
}

function matches(element: Element, label: string | RegExp) {
	const names = [
		element.textContent?.trim() ?? '',
		element.getAttribute('aria-label') ?? '',
		element.getAttribute('title') ?? ''
	];
	return names.some(name => (typeof label === 'string' ? name === label : label.test(name)));
}

/** Every element with this role, or tag for `button`, `a`, `input`, anywhere in the page. */
export function allByRole(role: string, label?: string | RegExp): HTMLElement[] {
	const tags: Record<string, string> = {button: 'button', link: 'a', textbox: 'input,textarea'};
	const selector = [`[role="${role}"]`, tags[role]].filter(Boolean).join(',');
	return [...document.body.querySelectorAll<HTMLElement>(selector)].filter(
		element => label === undefined || matches(element, label)
	);
}

export function byRole(role: string, label: string | RegExp): HTMLElement {
	const found = allByRole(role, label);
	if (found.length === 0) {
		const seen = allByRole(role).map(element => element.textContent?.trim() || element.getAttribute('aria-label') || element.getAttribute('title'));
		throw new Error(`no ${role} named ${label}. Found: ${JSON.stringify(seen)}`);
	}
	return found[0]!;
}

export function button(label: string | RegExp) {
	return byRole('button', label);
}

/** The first element whose own text is exactly `text`. */
export function byText(text: string | RegExp): HTMLElement {
	const all = [...document.body.querySelectorAll<HTMLElement>('*')];
	const found = all.find(element => {
		const own = [...element.childNodes]
			.filter(node => node.nodeType === 3)
			.map(node => node.textContent)
			.join('')
			.trim();
		return typeof text === 'string' ? own === text : text.test(own);
	});
	if (!found) throw new Error(`no element with text ${text}. Page text: ${(document.body.textContent ?? '').slice(0, 600)}`);
	return found;
}

export async function click(element: Element) {
	await act(async () => {
		element.dispatchEvent(new MouseEvent('pointerdown', {bubbles: true, cancelable: true, button: 0}));
		element.dispatchEvent(new MouseEvent('mousedown', {bubbles: true, cancelable: true, button: 0}));
		element.dispatchEvent(new MouseEvent('pointerup', {bubbles: true, cancelable: true, button: 0}));
		element.dispatchEvent(new MouseEvent('mouseup', {bubbles: true, cancelable: true, button: 0}));
		(element as HTMLElement).click();
	});
	await settle(2);
}

/** Set a controlled input's value the way typing does, so React sees the change. */
export async function type(element: Element, value: string) {
	const input = element as HTMLInputElement | HTMLTextAreaElement;
	const prototype = input instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
	const setter = Object.getOwnPropertyDescriptor(prototype, 'value')!.set!;
	await act(async () => {
		setter.call(input, value);
		input.dispatchEvent(new Event('input', {bubbles: true}));
		input.dispatchEvent(new Event('change', {bubbles: true}));
	});
	await settle(1);
}

export async function press(target: Element | Document | Window, key: string, init: KeyboardEventInit = {}) {
	await act(async () => {
		target.dispatchEvent(new KeyboardEvent('keydown', {key, bubbles: true, cancelable: true, ...init}));
		target.dispatchEvent(new KeyboardEvent('keyup', {key, bubbles: true, cancelable: true, ...init}));
	});
	await settle(1);
}

/** What `media.formats` answers in a build that has everything. */
export const everyFormat: MediaFormatsOutput = {
	derivatives: [
		{kind: 'thumb', extensions: ['jpg', 'png', 'heic', 'pdf'], content_kinds: ['video'], max_bytes: null},
		{kind: 'thumbstrip', extensions: [], content_kinds: ['video'], max_bytes: null},
		{kind: 'proxy', extensions: [], content_kinds: ['video'], max_bytes: 5 * 1024 ** 3},
		{kind: 'transcript', extensions: [], content_kinds: ['audio', 'video'], max_bytes: null},
		{kind: 'gaussian_splat', extensions: ['jpg', 'png'], content_kinds: [], max_bytes: null}
	]
};

let nextFile = 0;

/** A local file entry. Override only what the test is about. */
export function fileFixture(overrides: Partial<File> = {}): File {
	nextFile += 1;
	const name = overrides.name ?? `report-${nextFile}`;
	const extension = overrides.extension === undefined ? 'pdf' : overrides.extension;
	const fullName = extension ? `${name}.${extension}` : name;
	return {
		id: `00000000-0000-4000-8000-${String(nextFile).padStart(12, '0')}`,
		wing_path: {Physical: {device_slug: 'laptop', path: `/home/user/Documents/${fullName}`}},
		kind: 'File',
		name,
		extension,
		size: 2048,
		directory_size: null,
		content_identity: null,
		alternate_paths: [],
		tags: [],
		favorite: false,
		sidecars: [],
		image_media_data: null,
		video_media_data: null,
		audio_media_data: null,
		created_at: '2026-01-02T03:04:05Z',
		modified_at: '2026-02-03T04:05:06Z',
		accessed_at: null,
		content_kind: 'document',
		is_local: true,
		duration_seconds: null,
		...overrides
	} as File;
}

export {act, i18n, queryClient};

export interface CapturedItem {
	type?: string;
	label?: string;
	onClick?: () => void;
	disabled?: boolean;
	variant?: string;
	keybind?: string;
	submenu?: CapturedItem[];
}

/**
 * Receive context menus the way the desktop host does. On the `tauri` platform
 * `useContextMenu` hands the visible items to `window.__WINGDRIVE__.showContextMenu`;
 * this records them so a test can read the labels and run an item.
 */
export function captureMenus() {
	const menus: CapturedItem[][] = [];
	const host = window as unknown as {__WINGDRIVE__?: Record<string, unknown>};
	host.__WINGDRIVE__ = {
		...host.__WINGDRIVE__,
		showContextMenu: async (items: CapturedItem[]) => {
			menus.push(items);
		}
	};
	const last = () => {
		const menu = menus[menus.length - 1];
		if (!menu) throw new Error('no context menu was shown');
		return menu;
	};
	const flatten = (items: CapturedItem[]): CapturedItem[] =>
		items.flatMap(item => [item, ...(item.submenu ? flatten(item.submenu) : [])]);
	return {
		menus,
		last,
		/** Labels of the last menu, top level only, with `---` for separators. */
		labels: () => last().map(item => (item.type === 'separator' ? '---' : (item.label ?? ''))),
		/** An item of the last menu by label, searching submenus too. */
		item: (label: string) => {
			const found = flatten(last()).find(item => item.label === label);
			if (!found) {
				throw new Error(`no menu item "${label}". Items: ${JSON.stringify(flatten(last()).map(item => item.label))}`);
			}
			return found;
		},
		/** Run an item of the last menu. */
		choose: async (label: string) => {
			const found = flatten(last()).find(item => item.label === label);
			if (!found?.onClick) throw new Error(`no runnable menu item "${label}"`);
			await act(async () => {
				await found.onClick!();
			});
			await settle(2);
		}
	};
}

/** Dispatch a right click at an element. */
export async function contextMenu(element: Element) {
	await act(async () => {
		element.dispatchEvent(new MouseEvent('contextmenu', {bubbles: true, cancelable: true, clientX: 10, clientY: 20}));
	});
	await settle(2);
}

/** Run a function that opens a dialog (or changes state outside React) and wait for the result. */
export async function run(change: () => unknown) {
	await act(async () => {
		await change();
	});
	await settle(3);
}

/**
 * Open a dialog through its `use...Dialog()` function. The dialog manager returns a
 * promise that settles when the dialog closes, so it is not awaited here.
 */
export async function openDialog(open: () => unknown) {
	await act(async () => {
		void open();
	});
	await settle(3);
}

/** Buttons, inputs and text of the page, for an error message or while writing a test. */
export function describePage() {
	const label = (element: Element) =>
		element.textContent?.trim() || element.getAttribute('aria-label') || element.getAttribute('title') || '';
	return {
		text: document.body.textContent ?? '',
		buttons: allByRole('button').map(label),
		inputs: [...document.body.querySelectorAll<HTMLInputElement>('input,textarea,select')].map(
			input => `${input.tagName.toLowerCase()}[${input.getAttribute('type') ?? ''}] ${input.name || input.placeholder || input.getAttribute('aria-label') || ''}=${input.value}`
		)
	};
}

/**
 * Give every element a size. happy-dom does no layout, so virtualised lists see a
 * viewport of zero and render no rows. With this, each element measures
 * `width` x `height` and a `ResizeObserver` reports that size once on observe.
 * Returns a function that restores the defaults.
 */
export function fakeLayout(width = 1200, height = 800) {
	const prototype = HTMLElement.prototype;
	const names = ['offsetWidth', 'offsetHeight', 'clientWidth', 'clientHeight', 'scrollWidth', 'scrollHeight'] as const;
	const previous = names.map(name => Object.getOwnPropertyDescriptor(prototype, name));
	for (const name of names) {
		Object.defineProperty(prototype, name, {
			configurable: true,
			get: () => (name.endsWith('Width') ? width : height)
		});
	}
	const previousRect = prototype.getBoundingClientRect;
	prototype.getBoundingClientRect = () =>
		({x: 0, y: 0, top: 0, left: 0, right: width, bottom: height, width, height, toJSON() {}}) as DOMRect;

	const previousObserver = globalThis.ResizeObserver;
	class ImmediateResizeObserver {
		constructor(private callback: ResizeObserverCallback) {}
		observe(target: Element) {
			const size = {inlineSize: width, blockSize: height};
			const entry = {
				target,
				contentRect: target.getBoundingClientRect(),
				borderBoxSize: [size],
				contentBoxSize: [size],
				devicePixelContentBoxSize: [size]
			} as unknown as ResizeObserverEntry;
			queueMicrotask(() => this.callback([entry], this as unknown as ResizeObserver));
		}
		unobserve() {}
		disconnect() {}
	}
	globalThis.ResizeObserver = ImmediateResizeObserver as unknown as typeof ResizeObserver;

	return () => {
		names.forEach((name, index) => {
			const descriptor = previous[index];
			if (descriptor) Object.defineProperty(prototype, name, descriptor);
			else delete (prototype as unknown as Record<string, unknown>)[name];
		});
		prototype.getBoundingClientRect = previousRect;
		globalThis.ResizeObserver = previousObserver;
	};
}

export async function doubleClick(element: Element) {
	await act(async () => {
		element.dispatchEvent(new MouseEvent('dblclick', {bubbles: true, cancelable: true, button: 0, detail: 2}));
	});
	await settle(3);
}
