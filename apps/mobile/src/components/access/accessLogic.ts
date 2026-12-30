import type {
	AccessRequest,
	DeviceAccess,
	DeviceChoice,
	DeviceLibrary,
	LibraryAccess,
	LibraryDevice,
	Role,
	UnchangedLibrary,
} from "@wingdrive/ts-client/generated/types";
import type { Message } from "../wingdrop/wingdropLogic";

/** The roles that a person can give. A second manager needs a recovery way, which no version has yet. */
export const ROLES = ["viewer", "editor"] as const satisfies readonly Role[];
export type GivenRole = (typeof ROLES)[number];

const ROLE_TEXT = {
	viewer: "Can view",
	editor: "Can edit",
	manager: "Manages this library",
} as const satisfies Record<Role, string>;

/** A role in words, also when there is none. */
export const roleText = (role: Role | null | undefined): string => (role ? ROLE_TEXT[role] : "No access");

export type Answer = DeviceChoice["type"];

export const ANSWER_TEXT = {
	everything: "Everything. This is my device.",
	libraries: "Only what I choose",
	nothing: "Nothing, only Wingdrop",
} as const satisfies Record<Answer, string>;

/** Libraries in which this phone gave the device something, or could take it back. */
const givenHere = (library: DeviceLibrary) => library.can_change && !!library.given && library.given !== "manager";

/**
 * The answer about a device that is in force, or null while nobody answered. A library that was
 * shared with the device is an answer too, even when the question was never on screen.
 */
export function answerOf({ choice, libraries }: Pick<DeviceAccess, "choice" | "libraries">): Answer | null {
	if (choice === "nothing") return "nothing";
	if (choice === "chosen") return "libraries";
	if (choice) return "everything";
	return libraries.some(givenHere) ? "libraries" : null;
}

/** The answer in words. "Everything" says so when it is only for looking. */
export function answerMessage(access: Pick<DeviceAccess, "choice" | "libraries">): string {
	const { choice } = access;
	if (choice && typeof choice === "object" && choice.everything === "viewer") return "Everything, but only to view";
	const answer = answerOf(access);
	return answer ? ANSWER_TEXT[answer] : "Waiting for your answer";
}

/** Why a device has its role in a library, or null when the role says it already. */
export function originMessage(library: DeviceLibrary): Message | null {
	const { role, given, every_paired_device: every, can_change: here, manager_name: manager } = library;
	if (!role || role === "manager") return null;
	if (!given) return { key: "Every paired device has this here" };
	if (every && every === role && every !== given) {
		return { key: "You gave less. Every paired device has this here, and the larger one counts." };
	}
	return here || !manager ? { key: "You chose this" } : { key: "{{name}} chose this", values: { name: manager } };
}

/** Why this phone cannot change the access of devices to a library, or null when it can. */
export function lockedMessage(library: Pick<DeviceLibrary, "can_change" | "manager_name">): Message | null {
	if (library.can_change) return null;
	return library.manager_name == null ? { key: "First say who manages this library." } : managedBy(library.manager_name);
}

/** A manager can have no name: an older device did not say it. */
const managedBy = (name: string): Message =>
	name
		? { key: "{{name}} manages this library. Change it there.", values: { name } }
		: { key: "Another device manages this library. Change it there." };

/** Why a library kept the access of a device, for the person who just answered something else. */
export function unchangedMessage(
	{ cause, library_id }: UnchangedLibrary,
	{ device_name: device, libraries }: Pick<DeviceAccess, "device_name" | "libraries">,
): Message {
	// The core names the manager and not that it is this device. Two devices can have the same name.
	const manages = libraries.some((library) => library.library_id === library_id && library.given === "manager");
	if (manages || cause.type === "manager") {
		return { key: "{{name}} manages this library itself, so it keeps its access.", values: { name: device } };
	}
	switch (cause.type) {
		case "not_manager":
			return managedBy(cause.manager_name);
		case "no_manager_yet":
			return { key: "This library waits until you say who manages it. Then you can give access to it." };
		case "every_paired_device":
			return {
				key:
					cause.role === "viewer"
						? "Every paired device can view this library. Turn that off in the library, or choose “Nothing, only Wingdrop”."
						: "Every paired device can edit this library. Turn that off in the library, or choose “Nothing, only Wingdrop”.",
			};
	}
}

/** The role of the device in each library, as the choice "Only what I choose" starts with it. */
export function rolesNow({ libraries }: Pick<DeviceAccess, "libraries">): Record<string, GivenRole> {
	const roles: Record<string, GivenRole> = {};
	for (const library of libraries) {
		const role = library.can_change ? library.given : null;
		if (role === "viewer" || role === "editor") roles[library.library_id] = role;
	}
	return roles;
}

/**
 * What the core is asked for. A library of another manager keeps its role: this phone cannot change
 * it, and to leave it out would ask for that.
 */
export function choiceOf(
	answer: Answer,
	roles: Readonly<Record<string, GivenRole>>,
	{ libraries }: Pick<DeviceAccess, "libraries">,
): DeviceChoice {
	if (answer === "nothing") return { type: "nothing" };
	if (answer === "everything") return { type: "everything", role: "editor" };
	return {
		type: "libraries",
		libraries: libraries.flatMap(({ library_id, can_change, role }) => {
			const wanted = can_change ? roles[library_id] : role === "manager" ? null : role;
			return wanted ? [{ library_id, role: wanted }] : [];
		}),
	};
}

/** Libraries that nobody manages, and that this phone manages from the moment it gives access to them. */
export function managedFromNow(
	answer: Answer | null,
	roles: Readonly<Record<string, GivenRole>>,
	{ libraries }: Pick<DeviceAccess, "libraries">,
): string[] {
	if (answer !== "everything" && answer !== "libraries") return [];
	return libraries
		.filter((library) => library.can_change && library.manager_name == null)
		.filter((library) => answer === "everything" || roles[library.library_id])
		.map((library) => library.library_name);
}

/**
 * Where a library stands:
 * - `alone`: no other device has it, and it needs no manager yet
 * - `unnamed`: several devices have it, and nobody manages it. It waits.
 * - `unconfirmed`: its manager has not let this phone in. It waits.
 * - `here`: this phone manages it
 * - `there`: another device manages it, and this phone has a role
 */
export type LibraryState = "alone" | "unnamed" | "unconfirmed" | "here" | "there";

export function libraryState(access: LibraryAccess): LibraryState {
	if (access.managed_here) return "here";
	if (access.manager_name != null) {
		return access.devices.some((device) => device.this_device && device.role) ? "there" : "unconfirmed";
	}
	return access.devices.some((device) => !device.this_device) ? "unnamed" : "alone";
}

/** A question that is open, for the entry that leads to it. */
export type Waiting =
	| { kind: "request"; request: AccessRequest }
	| { kind: "library"; access: LibraryAccess; state: "unnamed" | "unconfirmed" };

/**
 * Everything that waits, first what this phone can answer. A library with an open question of a
 * manager counts once, and what a device wants to see counts only while the device asks.
 */
export function waitingFor(
	requests: readonly AccessRequest[],
	libraries: readonly LibraryAccess[],
): Waiting[] {
	const asked = new Set(
		requests.flatMap(({ question }) => (question.type === "manager" ? [question.library_id] : [])),
	);
	const inState = (state: "unnamed" | "unconfirmed") =>
		libraries
			.filter((access) => libraryState(access) === state && !asked.has(access.library_id))
			.map((access) => ({ kind: "library" as const, access, state }));
	return [
		...requests.map((request) => ({ kind: "request" as const, request })),
		...inState("unnamed"),
		...inState("unconfirmed"),
	];
}

/** Whether something waits for this person here, and not only on the device of a manager. */
export const waitsHere = (waiting: readonly Waiting[]) =>
	waiting.some((item) => item.kind === "request" || item.state === "unnamed");

/** One line about what waits first. */
export function waitingMessage(waiting: Waiting, name: (library: string) => string = (library) => library): Message {
	if (waiting.kind === "library") {
		const library = name(waiting.access.library_name);
		return waiting.state === "unnamed"
			? { key: "{{library}}: who manages this library?", values: { library } }
			: {
					key: "{{library}}: {{name}} has to confirm this phone",
					values: { library, name: waiting.access.manager_name ?? "" },
				};
	}
	const { device_name, question } = waiting.request;
	switch (question.type) {
		case "look":
			return { key: "{{name}} wants to see your libraries", values: { name: device_name } };
		case "manager":
			return {
				key: "{{name}} wants to manage {{library}}",
				values: { name: device_name, library: name(question.library_name) },
			};
		case "library":
			return {
				key: "{{name}} wants to put {{library}} on this phone",
				values: { name: device_name, library: name(question.library_name) },
			};
	}
}

/** Devices without an answer: they see only what every paired device sees. */
export const unanswered = (devices: readonly DeviceAccess[]) => devices.filter((device) => answerOf(device) === null);

/**
 * Paired devices that see nothing since the update and are in no library. Those that are in one are
 * confirmed with the library.
 */
export function lostAccess(devices: readonly DeviceAccess[], libraries: readonly LibraryAccess[]): DeviceAccess[] {
	const registered = new Set(libraries.flatMap(({ devices }) => devices.map(({ device_id }) => device_id)));
	return unanswered(devices).filter(
		(device) => !registered.has(device.device_id) && device.libraries.every((library) => !library.role),
	);
}

/** Whether this phone can write down a registered device: only one that is paired proved its key here. */
export const canConfirm = (device: LibraryDevice): device is LibraryDevice & { device_id: string } =>
	!device.this_device && device.paired && !!device.device_id;

/** The core has no `access.*` operations. */
export const needsUpdate = (error: unknown) => /Unknown (method|core query|core action)/i.test(textOf(error));

/** Without networking the core knows no paired device. */
export const isOffline = (error: unknown) => /Networking not initialized/i.test(textOf(error));

const textOf = (error: unknown) => (error instanceof Error ? error.message : String(error));

const PROBLEMS: readonly [RegExp, string][] = [
	[/Networking not initialized/i, "Networking is off on this phone. Turn it on in Settings, then start WingDrive again."],
	[/no longer open/i, "This question is no longer open."],
	[/Device \S+ not found/i, "This device is no longer paired with this phone."],
	[/library is not open|Library \S+ not found/i, "This library is not open on this phone."],
	[/also on other devices and nobody manages it/i, "First say who manages this library."],
	[/Only the computer that manages/i, "Another device manages this library. Change it there."],
	[/key store does not answer/i, "This phone cannot read its keys now. Unlock it and try again."],
	[/access to this library too often/i, "The access to this library was changed too often. No more changes fit."],
];

/** What went wrong, in the language of the app when the reason is known. */
export function describeProblem(error: unknown): string {
	if (needsUpdate(error)) return "WingDrive needs an update before it can show who may see what.";
	const text = textOf(error);
	return PROBLEMS.find(([pattern]) => pattern.test(text))?.[1] ?? text;
}
