import type {Monitor} from '@tauri-apps/api/window';

export type Placement = {
	display: string | null;
	originX: number;
	originY: number;
	x: number;
	y: number;
	width: number;
	height: number;
	maximized: boolean;
};

export function usableMonitor(m: Monitor): boolean {
	const {position, size} = m.workArea;
	return (
		[position.x, position.y, size.width, size.height, m.scaleFactor].every(
			Number.isFinite
		) &&
		m.scaleFactor > 0 &&
		size.width > 0 &&
		size.height > 0
	);
}

export function restoreBounds(
	saved: Placement,
	monitors: Monitor[],
	fallback: Monitor
) {
	if (
		!saved ||
		typeof saved.maximized !== 'boolean' ||
		![
			saved.x,
			saved.y,
			saved.width,
			saved.height,
			saved.originX,
			saved.originY
		].every(Number.isFinite) ||
		saved.width <= 0 ||
		saved.height <= 0
	)
		return null;
	const available = monitors.filter(usableMonitor);
	const primary = usableMonitor(fallback) ? fallback : available[0];
	if (!primary) return null;
	const matches = available.filter((m) => m.name === saved.display);
	const monitor =
		matches.find(
			(m) =>
				m.position.x === saved.originX && m.position.y === saved.originY
		) ?? (matches.length === 1 ? matches[0] : primary);
	const {position, size} = monitor.workArea;
	const px = (value: number) => Math.round(value * monitor.scaleFactor);
	const width = Math.min(size.width, Math.max(1, px(saved.width)));
	const height = Math.min(size.height, Math.max(1, px(saved.height)));
	return {
		x: position.x + Math.max(0, Math.min(px(saved.x), size.width - width)),
		y:
			position.y +
			Math.max(0, Math.min(px(saved.y), size.height - height)),
		width,
		height,
		maximized: saved.maximized
	};
}
