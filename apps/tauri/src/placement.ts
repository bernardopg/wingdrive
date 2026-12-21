import {
	availableMonitors,
	currentMonitor,
	getCurrentWindow,
	PhysicalPosition,
	PhysicalSize,
	primaryMonitor
} from '@tauri-apps/api/window';
import {restoreBounds, usableMonitor, type Placement} from './geometry';

export async function installPlacement() {
	const win = getCurrentWindow();
	if (!/^(main$|explorer-|settings-)/.test(win.label)) return;
	const key = 'wingdrive.placement.v1.' + win.label;
	let last: Placement | undefined;
	try {
		let saved: Placement | undefined;
		try {
			saved = JSON.parse(localStorage.getItem(key) ?? 'null');
		} catch {
			// A corrupt preference must not prevent fitting the initial window.
		}
		const monitors = await availableMonitors();
		const preferred = (await primaryMonitor()) ?? (await currentMonitor());
		const fallback =
			preferred && usableMonitor(preferred)
				? preferred
				: monitors.find(usableMonitor);
		if (!fallback) throw new Error('No usable work area');
		const outer = await win.outerSize();
		const inner = await win.innerSize();
		const frameWidth = Math.max(0, outer.width - inner.width);
		const frameHeight = Math.max(0, outer.height - inner.height);
		const initial = {
			display: fallback.name,
			originX: fallback.position.x,
			originY: fallback.position.y,
			x: 0,
			y: 0,
			width: outer.width / fallback.scaleFactor,
			height: outer.height / fallback.scaleFactor,
			maximized: false
		};
		const oversized =
			outer.width > fallback.workArea.size.width ||
			outer.height > fallback.workArea.size.height;
		const restored = saved && restoreBounds(saved, monitors, fallback);
		const bounds =
			restored ??
			(oversized ? restoreBounds(initial, monitors, fallback) : null);
		if (bounds) {
			last = restored ? saved : undefined;
			await win.setSize(
				new PhysicalSize(
					Math.max(1, bounds.width - frameWidth),
					Math.max(1, bounds.height - frameHeight)
				)
			);
			await win
				.setPosition(new PhysicalPosition(bounds.x, bounds.y))
				.catch(console.warn);
			if (
				bounds.maximized ||
				(oversized &&
					(bounds.width === fallback.workArea.size.width ||
						bounds.height === fallback.workArea.size.height))
			)
				await win.maximize();
		}
	} catch (error) {
		console.warn('Window placement unavailable', error);
	}
	let revision = 0;
	let timer: ReturnType<typeof setTimeout>;
	async function capture(generation: number) {
		const [monitor, size, position, minimized, maximized, fullscreen] =
			await Promise.all([
				currentMonitor(),
				win.outerSize(),
				win.outerPosition(),
				win.isMinimized(),
				win.isMaximized(),
				win.isFullscreen()
			]);
		if (
			generation !== revision ||
			!monitor ||
			!usableMonitor(monitor) ||
			minimized ||
			fullscreen ||
			!size.width ||
			!size.height
		)
			return;
		const scale = monitor.scaleFactor;
		if (!maximized || !last) {
			last = {
				display: monitor.name,
				originX: monitor.position.x,
				originY: monitor.position.y,
				x: (position.x - monitor.workArea.position.x) / scale,
				y: (position.y - monitor.workArea.position.y) / scale,
				width: size.width / scale,
				height: size.height / scale,
				maximized
			};
		} else {
			// A maximized window can move to another display without a normal resize.
			last = {
				...last,
				display: monitor.name,
				originX: monitor.position.x,
				originY: monitor.position.y
			};
		}
		localStorage.setItem(key, JSON.stringify({...last, maximized}));
	}
	function schedule() {
		clearTimeout(timer);
		const generation = ++revision;
		timer = setTimeout(
			() => void capture(generation).catch(console.warn),
			150
		);
	}
	await Promise.all([
		win.onMoved(schedule),
		win.onResized(schedule),
		win.onScaleChanged(schedule)
	]);
	schedule();
}
