import type {
	AccessRequest,
	DeviceAccess,
	DeviceChoice,
	DeviceLibrary,
	LibraryAccess,
	LibraryDevice,
	Role,
	UnchangedCause
} from './generated/types';

/** A role that a person can give. No operation names a second manager before SEC-016. */
export type GivenRole = Exclude<Role, 'manager'>;

/** In the order of a list: the smaller one first. */
export const GIVEN_ROLES = ['viewer', 'editor'] as const satisfies readonly GivenRole[];

/** The three answers to "What may this device see?". */
export type AccessChoice = 'everything' | 'chosen' | 'nothing';

/** The answer that the core has for a device, or null while nobody answered. */
export function currentChoice({choice}: Pick<DeviceAccess, 'choice'>): AccessChoice | null {
	if (!choice) return null;
	return typeof choice === 'string' ? choice : 'everything';
}

/** The role behind the answer "everything", or null for every other answer. */
export function everythingRole({choice}: Pick<DeviceAccess, 'choice'>): GivenRole | null {
	const role = choice && typeof choice === 'object' ? choice.everything : null;
	return role && role !== 'manager' ? role : null;
}

/**
 * Where the role of a device in a library comes from, or null without a role. The larger role
 * counts, so with `every_paired_device` a smaller answer about this device changes nothing.
 */
export type RoleSource = 'device' | 'every_paired_device' | 'both';

export function roleSource({role, given, every_paired_device: every}: DeviceLibrary): RoleSource | null {
	if (!role) return null;
	if (role === given) return role === every ? 'both' : 'device';
	return 'every_paired_device';
}

/** Who can change the role of a device in a library. */
export type WhoCanChange =
	| {kind: 'this_computer'}
	/** The device manages the library itself */
	| {kind: 'the_device'}
	| {kind: 'another_computer'; name: string}
	/** The library is on several devices, and its first manager has to be named */
	| {kind: 'nobody_yet'};

export function whoCanChange(library: DeviceLibrary): WhoCanChange {
	if (library.given === 'manager') return {kind: 'the_device'};
	if (library.can_change) return {kind: 'this_computer'};
	return library.manager_name ? {kind: 'another_computer', name: library.manager_name} : {kind: 'nobody_yet'};
}

/** A role per library ID. A library that is missing is not given to the device. */
export type LibraryRoles = Readonly<Record<string, GivenRole>>;

/** What was given to this device alone, without what every paired device has. */
export function givenRoles({libraries}: Pick<DeviceAccess, 'libraries'>): LibraryRoles {
	const roles: Record<string, GivenRole> = {};
	for (const {library_id, given} of libraries) {
		if (given && given !== 'manager') roles[library_id] = given;
	}
	return roles;
}

/**
 * The answer "only these libraries" for `access.set_device`.
 *
 * The operation takes the whole list. A library that another computer manages goes in with the
 * role that it has, so that the core reports only what the person tried to change.
 */
export function onlyLibraries(access: Pick<DeviceAccess, 'libraries'>, roles: LibraryRoles): DeviceChoice {
	const present = givenRoles(access);
	return {
		type: 'libraries',
		libraries: access.libraries.flatMap((library) => {
			const role = (library.can_change ? roles : present)[library.library_id];
			return role ? [{library_id: library.library_id, role}] : [];
		})
	};
}

/** The present answer for a device with another role in one library; null takes it away. */
export function withLibrary(
	access: Pick<DeviceAccess, 'libraries'>,
	libraryId: string,
	role: GivenRole | null
): DeviceChoice {
	const roles: Record<string, GivenRole> = {...givenRoles(access)};
	if (role) roles[libraryId] = role;
	else delete roles[libraryId];
	return onlyLibraries(access, roles);
}

/**
 * Libraries that this computer starts to manage when it gives `roles` to a device, or all of its
 * libraries with "everything". A person should know that before they give the first access.
 */
export function startsToManage(
	access: Pick<DeviceAccess, 'libraries'>,
	roles: LibraryRoles | 'everything'
): DeviceLibrary[] {
	return access.libraries.filter(
		(library) =>
			library.can_change && !library.manager_name && (roles === 'everything' || roles[library.library_id])
	);
}

/**
 * Why a choice does not count in a library, as a key to translate and its values. `reason` of
 * the operation is an English sentence for the command line.
 */
export type UnchangedText =
	| {key: 'notManager'; name: string}
	| {key: 'noManagerYet'}
	| {key: 'manager'}
	| {key: 'everyPairedDevice'; role: Role};

export function unchangedText(cause: UnchangedCause): UnchangedText {
	switch (cause.type) {
		case 'not_manager':
			return {key: 'notManager', name: cause.manager_name};
		case 'no_manager_yet':
			return {key: 'noManagerYet'};
		case 'manager':
			return {key: 'manager'};
		case 'every_paired_device':
			return {key: 'everyPairedDevice', role: cause.role};
	}
}

/** A library on several devices whose first manager was not named. Until then it does not synchronize. */
export function needsManager({manager_name, devices}: Pick<LibraryAccess, 'manager_name' | 'devices'>): boolean {
	return !manager_name && devices.some((device) => !device.this_device);
}

/** A device in the list of a library, joined with what `access.devices` says about it. */
export interface LibraryDeviceRow extends LibraryDevice {
	/** False for a device that has access and did not open the library yet */
	joined: boolean;
}

/**
 * The devices of a library, this one first.
 *
 * The core lists a device that has access and never joined without its ID, and as not paired.
 * `access.devices` knows it by the same name and role, so the row gets its ID back and can be
 * changed like the others. It stays without one when no paired device fits.
 */
export function libraryDevices(
	library: Pick<LibraryAccess, 'library_id' | 'devices'>,
	paired: readonly Pick<DeviceAccess, 'device_id' | 'device_name' | 'libraries'>[]
): LibraryDeviceRow[] {
	const taken = new Set(library.devices.map((device) => device.device_id).filter(Boolean));
	return library.devices.map((device) => {
		if (device.device_id) return {...device, joined: true};
		const found = paired.find(
			(peer) =>
				peer.device_name === device.name &&
				!taken.has(peer.device_id) &&
				peer.libraries.some(({library_id, given}) => library_id === library.library_id && given === device.role)
		);
		if (!found) return {...device, joined: false};
		taken.add(found.device_id);
		return {...device, device_id: found.device_id, paired: true, joined: false};
	});
}

/** Something that waits for the person at this device. `id` stays the same while it waits. */
export type WaitingAnswer =
	/** Another computer wants to manage a library, or to put a copy of one here */
	| {kind: 'request'; id: string; request: AccessRequest}
	/** A library on several devices that nobody manages */
	| {kind: 'setup'; id: string; libraryId: string; libraryName: string}
	/** A paired device that nobody answered for, and that has no access or asked for more */
	| {kind: 'device'; id: string; deviceId: string; deviceName: string; asked: boolean};

/**
 * Everything that waits for an answer here, in the order in which it is best answered.
 *
 * A manager comes first, because accepting one also answers for the library. For that reason a
 * library is left out while a computer asks to manage it, and a device while a library that it
 * is in waits for its manager: the list of that library has the device.
 */
export function waitingAnswers({
	requests = [],
	libraries = [],
	devices = []
}: {
	requests?: readonly AccessRequest[];
	libraries?: readonly LibraryAccess[];
	devices?: readonly DeviceAccess[];
}): WaitingAnswer[] {
	const byTime = [...requests].sort((a, b) => a.at.localeCompare(b.at));
	const asks = (type: AccessRequest['question']['type']) =>
		byTime.filter(({question}) => question.type === type);
	const request = (request: AccessRequest): WaitingAnswer => ({
		kind: 'request',
		id: `request:${request.id}`,
		request
	});

	const managers = asks('manager');
	const claimed = new Set(managers.map(({question}) => question.type === 'manager' && question.library_id));
	const unmanaged = libraries.filter(needsManager);
	const setups = unmanaged
		.filter(({library_id}) => !claimed.has(library_id))
		.map(
			(library): WaitingAnswer => ({
				kind: 'setup',
				id: `setup:${library.library_id}`,
				libraryId: library.library_id,
				libraryName: library.library_name
			})
		);

	const looks = asks('look');
	const listed = new Set(unmanaged.flatMap((library) => library.devices.map((device) => device.device_id)));
	const undecided = devices.flatMap((device): WaitingAnswer[] => {
		if (device.choice || listed.has(device.device_id)) return [];
		const look = looks.find(({device_id}) => device_id === device.device_id);
		// One that asked waits also with a role: it can manage a library that it brought here.
		if (!look && device.libraries.some((library) => library.role)) return [];
		return [
			{
				kind: 'device',
				id: look ? `request:${look.id}` : `device:${device.device_id}`,
				deviceId: device.device_id,
				deviceName: device.device_name,
				asked: !!look
			}
		];
	});

	return [...managers.map(request), ...setups, ...asks('library').map(request), ...undecided];
}

/**
 * The question to show by itself next, or null. A device that did not ask is not a reason to
 * interrupt: it waits in the list. `seen` holds the IDs that were shown before.
 */
export function nextQuestion(
	waiting: readonly WaitingAnswer[],
	seen: {has(id: string): boolean}
): WaitingAnswer | null {
	return waiting.find((item) => !(item.kind === 'device' && !item.asked) && !seen.has(item.id)) ?? null;
}

export type AccessProblem =
	/** The core on the other side of this connection has no `access.*` operations */
	| {kind: 'old_version'}
	| {kind: 'not_manager'; name: string}
	| {kind: 'no_manager_yet'}
	/** The other device got the request, and its user has to answer */
	| {kind: 'waiting'}
	/** The other device does not let this one in, or cannot be reached */
	| {kind: 'not_let_in'}
	/** The question was answered elsewhere, or ended */
	| {kind: 'gone'}
	/** The device is not paired any more */
	| {kind: 'unpaired'}
	| {kind: 'network_off'}
	| {kind: 'other'; text: string};

/**
 * Why an operation about access did not work, from the message of the core. Clients translate
 * the kinds; `other` keeps the text of the core.
 */
export function accessProblem(error: unknown): AccessProblem {
	const text = String(error instanceof Error ? error.message : error);
	if (/Unknown method: (?:query|action):access\./.test(text)) return {kind: 'old_version'};
	const manager = 'Only the computer that manages this library can change who has access';
	const named = manager + ': ';
	const start = text.indexOf(named);
	if (start !== -1 && start + named.length < text.length) {
		return {kind: 'not_manager', name: text.slice(start + named.length)};
	}
	if (text.endsWith(manager)) return {kind: 'not_manager', name: ''};
	if (text.includes('nobody manages it yet')) return {kind: 'no_manager_yet'};
	if (text.includes('Waiting for an answer on the other device')) return {kind: 'waiting'};
	if (text.includes('does not give this device access to the library') || text.endsWith('Access denied')) {
		return {kind: 'not_let_in'};
	}
	if (text.includes('This request is no longer open')) return {kind: 'gone'};
	if (/Device [0-9a-f-]{36} not found/.test(text)) return {kind: 'unpaired'};
	if (/Networking not (?:initialized|available)/.test(text)) return {kind: 'network_off'};
	return {kind: 'other', text};
}
