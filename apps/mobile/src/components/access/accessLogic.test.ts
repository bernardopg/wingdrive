import { describe, expect, test } from "bun:test";
import type { Role, UnchangedCause } from "@wingdrive/ts-client/generated/types";
import en from "../../i18n/locales/en/common.json";
import pt from "../../i18n/locales/pt/common.json";
import { device, library, libraryAccess, member, phone, request, wantsToManage } from "../../__fixtures__/access";
import {
	ANSWER_TEXT, ROLES, answerMessage, answerOf, choiceOf, describeProblem, libraryState, lockedMessage, lostAccess,
	managedFromNow, needsUpdate, originMessage, roleText, rolesNow, unchangedMessage, waitingFor, waitingMessage, waitsHere,
} from "./accessLogic";

describe("the words of both apps", () => {
	const AGREED = {
		"What may this device see?": "O que este dispositivo pode ver?",
		"Everything. This is my device.": "Tudo. Este dispositivo é meu.",
		"Only what I choose": "Só o que eu escolher",
		"Nothing, only Wingdrop": "Nada, só Wingdrop",
		"Can view": "Pode ver",
		"Can edit": "Pode editar",
		"Manages this library": "Gerencia esta biblioteca",
		"Every paired device": "Todos os dispositivos pareados",
		"These are all mine": "São todos meus",
		"Waiting for your answer": "Esperando a sua resposta",
	};

	test("are the same on the phone as on the computer", () => {
		for (const [english, portuguese] of Object.entries(AGREED)) {
			expect((en as Record<string, string>)[english]).toBe(english);
			expect((pt as Record<string, string>)[english]).toBe(portuguese);
		}
		const used = [...Object.values(ANSWER_TEXT), ...(["viewer", "editor", "manager"] as Role[]).map(roleText)];
		for (const text of used) expect(Object.keys(AGREED)).toContain(text);
	});

	test("say nothing of grants, peers, nodes or ledgers", () => {
		const ours = Object.entries(en).slice(Object.keys(en).indexOf("What may this device see?"));
		for (const [, text] of ours) expect(text).not.toMatch(/\b(grant|peer|node|ledger)s?\b/i);
	});
});

describe("the answer about a device", () => {
	test("follows the core, and a library that was given here counts as one", () => {
		expect(answerOf(device("Desk"))).toBeNull();
		expect(answerOf(device("Desk", { choice: { everything: "editor" } }))).toBe("everything");
		expect(answerOf(device("Desk", { choice: "chosen" }))).toBe("libraries");
		expect(answerOf(device("Desk", { choice: "nothing" }))).toBe("nothing");
		expect(answerOf(device("Desk", { libraries: [library("Photos", { role: "viewer", given: "viewer" })] }))).toBe("libraries");
	});

	test("is missing when only the switch or another manager gives something", () => {
		const everyone = library("Photos", { role: "viewer", every_paired_device: "viewer" });
		const manages = library("Home", { role: "manager", given: "manager", can_change: false, manager_name: "Desk" });
		const access = device("Desk", { libraries: [everyone, manages] });
		expect(answerOf(access)).toBeNull();
		expect(answerMessage(access)).toBe("Waiting for your answer");
	});

	test("says when everything is only to view", () => {
		expect(answerMessage(device("Desk", { choice: { everything: "viewer" } }))).toBe("Everything, but only to view");
		expect(answerMessage(device("Desk", { choice: { everything: "editor" } }))).toBe("Everything. This is my device.");
	});
});

describe("where a role comes from", () => {
	test("names the switch, the person here or the manager there", () => {
		expect(originMessage(library("A", { role: "editor", every_paired_device: "editor" }))?.key).toBe("Every paired device has this here");
		expect(originMessage(library("A", { role: "editor", given: "editor" }))?.key).toBe("You chose this");
		expect(originMessage(library("A", { role: "editor", given: "editor", can_change: false, manager_name: "Desk" }))).toEqual({
			key: "{{name}} chose this", values: { name: "Desk" },
		});
		expect(originMessage(library("A", { role: "editor", given: "viewer", every_paired_device: "editor" }))?.key).toContain("the larger one counts");
	});

	test("adds nothing to a manager or to no access", () => {
		expect(originMessage(library("A"))).toBeNull();
		expect(originMessage(library("A", { role: "manager", given: "manager" }))).toBeNull();
	});

	test("says why this phone cannot change a library", () => {
		expect(lockedMessage(library("A"))).toBeNull();
		expect(lockedMessage(library("A", { can_change: false }))?.key).toBe("First say who manages this library.");
		expect(lockedMessage(library("A", { can_change: false, manager_name: "Desk" }))?.values).toEqual({ name: "Desk" });
		expect(lockedMessage(library("A", { can_change: false, manager_name: "" }))?.key).toBe(
			"Another device manages this library. Change it there.",
		);
	});
});

describe("what the core is asked for", () => {
	const access = device("Desk", {
		libraries: [
			library("Photos", { role: "viewer", given: "viewer" }),
			library("Papers"),
			library("Home", { role: "editor", given: "editor", can_change: false, manager_name: "Server" }),
			library("Work", { role: "manager", given: "manager", can_change: false, manager_name: "Desk" }),
			library("Old", { can_change: false }),
		],
	});

	test("saving everything keeps the role set on the command line", () => {
		for (const role of ROLES) {
			const current = device("Desk", { choice: { everything: role } });
			expect(choiceOf("everything", {}, current)).toEqual({ type: "everything", role });
		}
	});

	test("starts from the roles that this phone can change", () => {
		expect(rolesNow(access)).toEqual({ photos: "viewer" });
	});

	test("keeps the role of a library that another device manages, and never sends a manager", () => {
		expect(choiceOf("libraries", { papers: "editor" }, access)).toEqual({
			type: "libraries",
			libraries: [{ library_id: "papers", role: "editor" }, { library_id: "home", role: "editor" }],
		});
		expect(choiceOf("everything", {}, access)).toEqual({ type: "everything", role: "editor" });
		expect(choiceOf("nothing", { papers: "editor" }, access)).toEqual({ type: "nothing" });
	});

	test("knows which libraries this phone manages from then on", () => {
		expect(managedFromNow("everything", {}, access)).toEqual(["Photos", "Papers"]);
		expect(managedFromNow("libraries", { papers: "viewer" }, access)).toEqual(["Papers"]);
		expect(managedFromNow("nothing", {}, access)).toEqual([]);
		expect(managedFromNow(null, {}, access)).toEqual([]);
	});
});

describe("a library that kept the access", () => {
	const why = (cause: UnchangedCause, access = device("Desk")) =>
		unchangedMessage({ library_id: "photos", library_name: "Photos", cause, reason: "English for the command line" }, access);

	test("each cause has words of its own, and the English reason is never shown", () => {
		const causes: UnchangedCause[] = [
			{ type: "not_manager", manager_name: "Server" },
			{ type: "not_manager", manager_name: "" },
			{ type: "no_manager_yet" },
			{ type: "manager" },
			{ type: "every_paired_device", role: "viewer" },
			{ type: "every_paired_device", role: "editor" },
		];
		const keys = causes.map((cause) => why(cause).key);
		expect(new Set(keys).size).toBe(causes.length);
		for (const key of keys) {
			expect(key).not.toContain("command line");
			expect((pt as Record<string, string>)[key]).toBeTruthy();
		}
	});

	test("a device that manages the library is not told to be changed on itself", () => {
		const access = device("Desk", { libraries: [library("Photos", { role: "manager", given: "manager", can_change: false })] });
		expect(why({ type: "not_manager", manager_name: "Desk" }, access).key).toBe(
			"{{name}} manages this library itself, so it keeps its access.",
		);
	});
});

describe("where a library stands", () => {
	test("tells waiting from working", () => {
		expect(libraryState(libraryAccess("Photos", { devices: [phone()] }))).toBe("alone");
		expect(libraryState(libraryAccess("Photos"))).toBe("unnamed");
		expect(libraryState(libraryAccess("Photos", { manager_name: "Pocket", managed_here: true }))).toBe("here");
		expect(libraryState(libraryAccess("Photos", { manager_name: "Desk" }))).toBe("unconfirmed");
		expect(libraryState(libraryAccess("Photos", { manager_name: "Desk", devices: [phone({ role: "editor" })] }))).toBe("there");
	});

	test("lists what waits once, first what this phone can answer", () => {
		const waiting = waitingFor(
			[wantsToManage("1", "Photos"), request("2", { type: "look" }, "Server")],
			[
				libraryAccess("Work", { manager_name: "Desk" }),
				libraryAccess("Photos"),
				libraryAccess("Home"),
				libraryAccess("Alone", { devices: [phone()] }),
			],
		);
		expect(waiting.map((item) => waitingMessage(item))).toEqual([
			{ key: "{{name}} wants to manage {{library}}", values: { name: "Desk", library: "Photos" } },
			{ key: "{{name}} wants to see your libraries", values: { name: "Server" } },
			{ key: "{{library}}: who manages this library?", values: { library: "Home" } },
			{ key: "{{library}}: {{name}} has to confirm this phone", values: { library: "Work", name: "Desk" } },
		]);
		expect(waitsHere(waiting)).toBe(true);
		expect(waitsHere(waiting.slice(3))).toBe(false);
	});
});

describe("devices that lost their access through the update", () => {
	test("are those without an answer, a role and a library", () => {
		const lost = device("Tablet");
		expect(
			lostAccess(
				[
					lost,
					device("Desk"),
					device("Server", { choice: "nothing" }),
					device("Laptop", { libraries: [library("Photos", { role: "viewer", every_paired_device: "viewer" })] }),
				],
				[libraryAccess("Photos", { devices: [phone(), member("Desk")] })],
			),
		).toEqual([lost]);
	});
});

describe("what went wrong", () => {
	test("an older core needs an update, and a phone without networking says so", () => {
		expect(needsUpdate(new Error("Operation failed: Unknown method: query:access.devices"))).toBe(true);
		expect(needsUpdate(new Error("Unknown core query: access.devices"))).toBe(true);
		expect(needsUpdate(new Error("Networking not initialized"))).toBe(false);
		expect(describeProblem(new Error("Internal error: Networking not initialized"))).toContain("Networking is off on this phone.");
	});

	test("the errors that the core can give have words in both languages", () => {
		for (const text of [
			"Unknown method: query:access.library",
			"Internal error: Networking not initialized",
			"Permission denied for action 'access': This request is no longer open",
			"Device 8f1c not found",
			"Internal error: This library is not open",
			"Permission denied for action 'access': This library is also on other devices and nobody manages it yet. Name this computer as its manager first, with `wing access manage`",
			"Permission denied for action 'access': Only the computer that manages this library can change who has access: Desk",
			"The key store does not answer: locked",
			"Permission denied for action 'access': This computer changed the access to this library too often. No more changes fit",
		]) {
			const said = describeProblem(new Error(text));
			expect(said).not.toBe(text);
			expect((pt as Record<string, string>)[said]).toBeTruthy();
		}
		expect(describeProblem("Disk full")).toBe("Disk full");
	});
});
