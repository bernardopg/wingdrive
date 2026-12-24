import {CheckCircle, Warning, WarningCircle, WifiSlash, type Icon} from '@phosphor-icons/react';
import {Tooltip} from '@wingdrive/primitives';
import type {DeviceSeverity} from '@wingdrive/ts-client';

import {describeDevice, type DeviceState} from './useDeviceHealth';

/** One shape per state, so that color is never the only difference. */
const LOOKS = {
	ok: {icon: CheckCircle, color: 'text-status-success'},
	warning: {icon: Warning, color: 'text-status-warning'},
	offline: {icon: WifiSlash, color: 'text-ink-dull'},
	error: {icon: WarningCircle, color: 'text-status-error'}
} satisfies Record<DeviceSeverity, {icon: Icon; color: string}>;

interface DeviceStatusProps {
	state: DeviceState;
	name: string;
	/** Leaves the label to screen readers. */
	iconOnly?: boolean;
	/** Pairs again. Given when that is what the device needs, it makes the state a button. */
	onPairAgain?: () => void;
}

/** The state of another device. The tooltip gives every reason and the route. */
export function DeviceStatus({state, name, iconOnly, onPairAgain}: DeviceStatusProps) {
	const {icon: Icon, color} = LOOKS[state.severity];
	const {label, details} = describeDevice(state, name);
	const content = (
		<>
			<Icon
				size={12}
				weight="fill"
				className={`${color} shrink-0`}
				role={iconOnly ? 'img' : undefined}
				aria-label={iconOnly ? label : undefined}
				aria-hidden={iconOnly ? undefined : true}
			/>
			{!iconOnly && <span className="truncate">{label}</span>}
		</>
	);
	const layout = 'flex min-w-0 items-center gap-1.5 text-xs font-medium';
	return (
		<Tooltip label={<Details lines={details} />}>
			{onPairAgain ? (
				<button
					type="button"
					onClick={onPairAgain}
					className={`${layout} text-status-error focus-visible:ring-accent rounded outline-none hover:underline focus-visible:ring-2`}
				>
					{content}
				</button>
			) : (
				<span data-severity={state.severity} className={`${layout} text-ink-dull`}>
					{content}
				</span>
			)}
		</Tooltip>
	);
}

function Details({lines}: {lines: string[]}) {
	return (
		<span className="flex max-w-64 flex-col gap-1">
			{lines.map((line) => (
				<span key={line}>{line}</span>
			))}
		</span>
	);
}
