import {allByRole, click, cleanup, mount, waitFor} from '../../__tests__/harness';
import {afterEach, describe, expect, mock, test} from 'bun:test';
import type {DeviceHealth} from '@wingdrive/ts-client';
import type {ReactElement} from 'react';

import cases from '../../../../ts-client/src/__fixtures__/deviceHealth.json';
import type {DeviceState} from './useDeviceHealth';

const {TooltipProvider} = await import('@wingdrive/primitives');
const {DeviceStatus} = await import('./DeviceStatus');
const {describeDevice} = await import('./useDeviceHealth');

afterEach(cleanup);

/** The app has one provider around everything. */
const inApp = {wrap: (child: ReactElement) => <TooltipProvider>{child}</TooltipProvider>};

function state(health: DeviceHealth, rest: Partial<DeviceState> = {}): DeviceState {
	return {...health, isConnected: true, needsPairing: false, connection: null, latency: null, ...rest};
}

describe('state of a device', () => {
	// The core, `wing` and the phone are tested with the same cases.
	for (const {name, isConnected, health} of cases as {name: string; isConnected: boolean; health: DeviceHealth}[]) {
		test(`shows what the core decided: ${name}`, async () => {
			const {host} = await mount(<DeviceStatus state={state(health, {isConnected})} name="Desk" />, inApp);
			expect(host.querySelector('[data-severity]')?.getAttribute('data-severity')).toBe(health.severity);
			const {label, details} = describeDevice(state(health, {isConnected}), 'Desk');
			expect(host.textContent).toBe(label);
			// Every reason in words: a missing text would show its key.
			expect([label, ...details].join(' ')).not.toContain('devices.');
			expect(details).toHaveLength(Math.max(1, health.reasons.length));
		});
	}

	test('names the route and the latency of a device that is fine', () => {
		const fine = state({severity: 'ok', reasons: []}, {connection: 'LocalNetwork', latency: 4});
		expect(describeDevice(fine, 'Desk')).toEqual({
			label: 'Local',
			details: ['Connected via local network', 'Latency: 4 ms']
		});
	});

	test('an icon alone still has a name', async () => {
		await mount(<DeviceStatus state={state({severity: 'warning', reasons: ['low_space']})} name="Desk" iconOnly />, inApp);
		expect(allByRole('img', 'Little space')).toHaveLength(1);
	});

	test('pairs again with a click', async () => {
		const onPairAgain = mock(() => {});
		const lost = state({severity: 'error', reasons: ['not_paired_there']}, {needsPairing: true});
		await mount(<DeviceStatus state={lost} name="Desk" onPairAgain={onPairAgain} />, inApp);
		await click(await waitFor(() => allByRole('button', 'Pair again')[0]));
		expect(onPairAgain).toHaveBeenCalledTimes(1);
	});
});
