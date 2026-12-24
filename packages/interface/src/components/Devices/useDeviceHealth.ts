import {
	deviceHealth,
	needsPairing,
	type ConnectionMethod,
	type Device,
	type DeviceHealth
} from '@wingdrive/ts-client';

import {useCoreQuery} from '../../contexts/WingDriveContext';
import {useEvent} from '../../hooks/useEvent';
import {i18n} from '../../i18n';

/** The state of a device, as the core decided it, with the route to it. */
export interface DeviceState extends DeviceHealth {
	isConnected: boolean;
	/** Nothing works with the device until it is paired again. */
	needsPairing: boolean;
	/** Null until the route is settled, and while the device is away */
	connection: ConnectionMethod | null;
	/** Round-trip time in milliseconds */
	latency: number | null;
}

/** The state of every device, for all the places that show one. */
export function useDeviceHealth() {
	const query = useCoreQuery({type: 'network.devices.list', input: {connectedOnly: false}}, {retry: false});
	useEvent('PairedDevicesChanged', () => void query.refetch());
	const {devices, unpairedCallers} = query.data ?? {};
	return {
		stateOf: (device: Pick<Device, 'id' | 'is_connected'>): DeviceState => {
			const paired = devices?.find(({id}) => id === device.id);
			// A device of the library that is not paired with this one, or one not read yet.
			const isConnected = paired?.isConnected ?? device.is_connected ?? false;
			const health = deviceHealth(paired ?? {isConnected});
			return {
				...health,
				isConnected,
				needsPairing: needsPairing(health),
				connection: paired?.connectionMethod ?? null,
				latency: paired?.latencyMs ?? null
			};
		},
		/** Devices that act as paired with this one, which has no record of them. Their names are not verified. */
		callers: unpairedCallers ?? []
	};
}

/** A relay is a reason of its own, `relay_only`. */
const CONNECTION_KEYS = {
	LocalNetwork: 'local',
	DirectInternet: 'direct',
	Tailscale: 'tailscale',
	RelayProxy: null
} satisfies Record<ConnectionMethod, string | null>;

/** The state in words: a short label, and everything there is to say about it. */
export function describeDevice(state: DeviceState, name: string): {label: string; details: string[]} {
	const t = i18n.getFixedT(null, 'navigation');
	const [reason] = state.reasons;
	const route = state.connection && CONNECTION_KEYS[state.connection];
	const details = state.reasons.map((reason) => t(`devices.health.${reason}.description`, {name}));
	if (route) details.push(t(`devices.connection.${route}Description`));
	if (state.latency !== null) details.push(t('devices.latency', {latency: state.latency}));
	return {
		label: reason
			? t(`devices.health.${reason}.label`)
			: t(route ? `devices.connection.${route}` : 'devices.connected'),
		details: details.length > 0 ? details : [t('devices.connected')]
	};
}
