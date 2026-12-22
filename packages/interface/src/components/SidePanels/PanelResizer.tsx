import clsx from 'clsx';
import {useEffect, useRef, type KeyboardEvent, type PointerEvent} from 'react';

import {useTranslation} from '../../i18n';
import {PANEL_LIMITS, type SidePanel} from '../../stores/panelWidths';

/** Pixels an arrow key moves the edge; Shift moves it further. */
const KEYBOARD_STEP = 16;
const KEYBOARD_LARGE_STEP = 64;

interface PanelResizerProps {
	panel: SidePanel;
	/** Id of the element whose width changes. */
	controls: string;
	width: number;
	max: number;
	/** The width under the pointer while dragging, then null once the drag ends. */
	onDrag(width: number | null): void;
	/** The width to keep. */
	onResize(width: number): void;
}

/**
 * The inner edge of a side panel. Drag it with a pointer, or focus it and use the arrow
 * keys, Home and End. A double click or Enter goes back to the default width, and Escape
 * gives up a drag.
 */
export function PanelResizer({panel, controls, width, max, onDrag, onResize}: PanelResizerProps) {
	const {t} = useTranslation('navigation');
	const {min, default: defaultWidth} = PANEL_LIMITS[panel];
	/** Dragging or pressing right widens the sidebar and narrows the Inspector. */
	const direction = panel === 'sidebar' ? 1 : -1;
	const clamp = (value: number) => Math.round(Math.min(Math.max(value, min), max));
	const stopDrag = useRef<(() => void) | null>(null);
	useEffect(() => () => stopDrag.current?.(), []);

	const startDrag = (event: PointerEvent<HTMLDivElement>) => {
		if (event.button !== 0 || stopDrag.current) return;
		const handle = event.currentTarget;
		const {pointerId, clientX: startX} = event;
		handle.setPointerCapture?.(pointerId);
		let next: number | null = null;

		const move = (moveEvent: globalThis.PointerEvent) => {
			if (moveEvent.pointerId !== pointerId) return;
			next = clamp(width + (moveEvent.clientX - startX) * direction);
			onDrag(next);
		};
		const stop = () => {
			handle.removeEventListener('pointermove', move);
			handle.removeEventListener('pointerup', finish);
			handle.removeEventListener('pointercancel', stop);
			window.removeEventListener('keydown', giveUp, true);
			if (handle.hasPointerCapture?.(pointerId)) handle.releasePointerCapture(pointerId);
			stopDrag.current = null;
			onDrag(null);
		};
		const finish = (endEvent: globalThis.PointerEvent) => {
			if (endEvent.pointerId !== pointerId) return;
			// A click without movement keeps the preference a narrow window may be limiting.
			if (next !== null) onResize(next);
			stop();
		};
		const giveUp = (keyEvent: globalThis.KeyboardEvent) => {
			if (keyEvent.key !== 'Escape') return;
			keyEvent.preventDefault();
			keyEvent.stopPropagation();
			stop();
		};
		handle.addEventListener('pointermove', move);
		handle.addEventListener('pointerup', finish);
		handle.addEventListener('pointercancel', stop);
		window.addEventListener('keydown', giveUp, true);
		stopDrag.current = stop;
	};

	const resizeWithKeys = (event: KeyboardEvent<HTMLDivElement>) => {
		if (event.altKey || event.ctrlKey || event.metaKey) return;
		const step = (event.shiftKey ? KEYBOARD_LARGE_STEP : KEYBOARD_STEP) * direction;
		const next = {
			ArrowRight: width + step,
			ArrowLeft: width - step,
			Home: min,
			End: max,
			Enter: defaultWidth
		}[event.key];
		if (next === undefined) return;
		event.preventDefault();
		// The Explorer listens to the arrow keys on the window.
		event.stopPropagation();
		onResize(clamp(next));
	};

	return (
		<div
			role="separator"
			aria-orientation="vertical"
			aria-label={t(panel === 'sidebar' ? 'panels.resizeSidebar' : 'panels.resizeInspector')}
			aria-controls={controls}
			aria-valuemin={min}
			aria-valuemax={max}
			aria-valuenow={width}
			aria-valuetext={t('panels.width', {width})}
			title={t('panels.resizeHint')}
			tabIndex={0}
			onPointerDown={startDrag}
			onDoubleClick={() => onResize(clamp(defaultWidth))}
			onKeyDown={resizeWithKeys}
			className={clsx(
				'group absolute inset-y-2 z-[70] flex w-2 cursor-col-resize touch-none justify-center outline-none',
				panel === 'sidebar' ? 'right-0' : 'left-0'
			)}
		>
			<div className="group-hover:bg-accent/40 group-focus-visible:bg-accent group-active:bg-accent/70 h-full w-0.5 rounded-full transition-colors" />
		</div>
	);
}
