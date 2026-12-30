import {useQueries, useQueryClient} from '@tanstack/react-query';
import {
	accessProblem,
	currentChoice,
	everythingRole,
	givenRoles,
	onlyLibraries,
	waitingAnswers,
	WIRE_METHODS,
	type AccessChoice,
	type DeviceAccess,
	type DeviceChoice,
	type Event,
	type GivenRole,
	type LibraryAccess,
	type LibraryRoles,
	type SetDeviceAccessOutput,
	type WaitingAnswer
} from '@wingdrive/ts-client';
import {useEffect, useMemo, useState} from 'react';

import {useCoreMutation, useCoreQuery, useWingDriveClient, type WingDriveClient} from '../../contexts/WingDriveContext';
import {useLibraries} from '../../hooks/useLibraries';

/** The last one says whether a device is connected, which the page of a device shows. */
const QUERIES = ['access.devices', 'access.library', 'access.requests', 'network.devices.list'];

/** Events after which an answer about access can be another one. */
const EVENTS = [
	'AccessChanged',
	'AccessRequested',
	// Also when a device connects or goes away.
	'PairedDevicesChanged',
	'LibraryOpened',
	'LibraryClosed',
	// Events were lost, so everything has to be read again.
	'Refresh'
];

const live = new WeakMap<WingDriveClient, {users: number; stop(): void}>();

/**
 * Reads every answer about access again when it can have changed. One subscription serves all
 * components of a window: with one each, an event would start the same requests several times.
 */
export function useAccessEvents() {
	const client = useWingDriveClient();
	const queryClient = useQueryClient();
	useEffect(() => {
		const known = live.get(client);
		if (known) known.users++;
		else {
			const refresh = () => {
				for (const query of QUERIES) void queryClient.invalidateQueries({queryKey: [query]});
			};
			const listen = (events: string[], resource_type?: string) => {
				let stopped = false;
				let stop: (() => void) | undefined;
				client
					.subscribeFiltered({event_types: events, resource_type}, (event: Event) => {
						// One connection can carry the events of several subscriptions.
						const name = typeof event === 'string' ? event : (Object.keys(event)[0] ?? '');
						if (events.includes(name)) refresh();
					})
					.then((unsubscribe) => {
						if (stopped) unsubscribe();
						else stop = unsubscribe;
					})
					// Without events the queries are still read when the window gets the focus.
					.catch(() => {});
				return () => {
					stopped = true;
					stop?.();
				};
			};
			const stops = [
				listen(EVENTS),
				// A device that joins a library is announced as a record of the library.
				listen(['ResourceChanged', 'ResourceChangedBatch', 'ResourceDeleted'], 'device')
			];
			live.set(client, {users: 1, stop: () => stops.forEach((stop) => stop())});
		}
		return () => {
			const entry = live.get(client);
			if (!entry || --entry.users > 0) return;
			entry.stop();
			live.delete(client);
		};
	}, [client, queryClient]);
}

const ALL_DEVICES = {device_id: null};
/** Another window or client can have answered while this one was in the background. */
const FRESH = {refetchOnWindowFocus: 'always' as const, staleTime: 0};

/** What each paired device may see. */
export function useDevicesAccess(options: {refetchInterval?: number | false} = {}) {
	useAccessEvents();
	return useCoreQuery({type: 'access.devices', input: ALL_DEVICES}, {...FRESH, ...options});
}

/** Who may use one library. */
export function useLibraryAccess(
	libraryId: string,
	options: {enabled?: boolean; refetchInterval?: number | false} = {}
) {
	useAccessEvents();
	return useCoreQuery({type: 'access.library', input: {library_id: libraryId}}, {...FRESH, ...options});
}

/** The questions of other devices. */
export function useAccessRequests() {
	useAccessEvents();
	return useCoreQuery({type: 'access.requests', input: null}, FRESH);
}

const NONE: WaitingAnswer[] = [];

/**
 * Everything that waits for the person at this device; see `waitingAnswers`. Empty until all
 * parts are read, so that nothing shows up that another part explains.
 */
export function useWaitingAnswers(): WaitingAnswer[] {
	const client = useWingDriveClient();
	const libraries = useLibraries();
	const requests = useAccessRequests();
	const devices = useDevicesAccess();
	const open = Array.isArray(libraries.data) ? libraries.data : [];
	const access = useQueries({
		queries: open.map(({id}) => ({
			// The key of `useCoreQuery`, so the page of a library shares the answer.
			queryKey: ['access.library', {library_id: id}],
			queryFn: () =>
				client.execute<{library_id: string}, LibraryAccess>(WIRE_METHODS.coreQueries['access.library'], {
					library_id: id
				}),
			...FRESH
		}))
	});
	const settled = [libraries, requests, devices, ...access].every((query) => !query.isLoading);
	const known = access.map(({data}) => data).filter((data) => data !== undefined);
	return useMemo(
		() =>
			settled ? waitingAnswers({requests: requests.data, devices: devices.data, libraries: known}) : NONE,
		// `known` is a new list in every render; its parts are not.
		// eslint-disable-next-line react-hooks/exhaustive-deps
		[settled, requests.data, devices.data, ...known]
	);
}

interface Draft {
	choice: AccessChoice;
	/** For "everything" */
	role: GivenRole;
	roles: LibraryRoles;
}

/**
 * The question "What may this device see?" for one paired device: the answer of the core, the
 * one that the person prepares, and what the core made of it. Nothing is shown as given before
 * the core says so.
 *
 * `justPaired` waits for a device that the core does not list yet.
 */
export function useDeviceChoice(deviceId: string, justPaired = false) {
	const queryClient = useQueryClient();
	const known = queryClient.getQueryData<DeviceAccess[]>(['access.devices', ALL_DEVICES]);
	const isListed = known?.some((device) => device.device_id === deviceId);
	const query = useDevicesAccess({refetchInterval: justPaired && known && !isListed ? 1000 : false});
	const save = useCoreMutation('access.set_device');
	const [draft, setDraft] = useState<Draft | null>(null);
	const [saved, setSaved] = useState<SetDeviceAccessOutput | null>(null);
	const access = query.data?.find((device) => device.device_id === deviceId);

	const current: Draft | null = access
		? {
				choice: currentChoice(access) ?? 'nothing',
				role: everythingRole(access) ?? 'editor',
				roles: givenRoles(access)
			}
		: null;
	const shown = draft ?? current;
	const edit = (change: Partial<Draft>) => {
		if (shown) setDraft({...shown, ...change});
	};

	const submit = async () => {
		if (!draft || !access || save.isPending) return;
		const choice: DeviceChoice =
			draft.choice === 'everything'
				? {type: 'everything', role: draft.role}
				: draft.choice === 'chosen'
					? onlyLibraries(access, draft.roles)
					: {type: 'nothing'};
		try {
			const output = await save.mutateAsync({device_id: deviceId, choice});
			queryClient.setQueryData<DeviceAccess[]>(['access.devices', ALL_DEVICES], (all) =>
				all?.map((device) => (device.device_id === deviceId ? output.access : device))
			);
			setSaved(output);
			setDraft(null);
		} catch {
			// `problem` has the reason, and the draft stays to try again.
		}
	};

	return {
		query,
		access,
		/** Null while nobody answered and nothing is picked: no answer is offered as the usual one. */
		choice: draft?.choice ?? (access ? currentChoice(access) : null),
		role: shown?.role ?? 'editor',
		roles: shown?.roles ?? {},
		isChanged: draft !== null,
		isSaving: save.isPending,
		problem: save.error ? accessProblem(save.error) : null,
		setChoice: (choice: AccessChoice) => edit({choice}),
		setRole: (role: GivenRole) => edit({role}),
		setLibrary: (libraryId: string, role: GivenRole | null) => {
			const roles: Record<string, GivenRole> = {...shown?.roles};
			if (role) roles[libraryId] = role;
			else delete roles[libraryId];
			edit({roles});
		},
		submit,
		/** What the core answered to the last change, until something else changes the access. */
		saved: saved && !draft && JSON.stringify(saved.access) === JSON.stringify(access) ? saved : null,
		changeAgain: () => setSaved(null)
	};
}

export type DeviceChoiceState = ReturnType<typeof useDeviceChoice>;
