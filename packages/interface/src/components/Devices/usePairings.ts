import {useCoreQuery} from '../../contexts/WingDriveContext';
import {useEvent} from '../../hooks/useEvent';

/**
 * Pairings that only one of the two devices has.
 *
 * Nothing works across such a pairing, although the devices may still connect. The core
 * finds out when they talk, and a new pairing under the same device repairs it.
 */
export function usePairings() {
	const query = useCoreQuery({type: 'network.devices.list', input: {connectedOnly: false}}, {retry: false});
	useEvent('PairedDevicesChanged', () => void query.refetch());
	const {devices, unpairedCallers} = query.data ?? {};
	return {
		/** The device said that it has no record of this pairing. */
		isForgottenBy: (deviceId: string) =>
			devices?.some(({id, knownThere}) => id === deviceId && knownThere === false) ?? false,
		/** Devices that act as paired with this one, which has no record of them. Their names are not verified. */
		callers: unpairedCallers ?? []
	};
}
