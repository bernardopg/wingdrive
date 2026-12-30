import { act, useEffect } from "react";
import { beforeEach, describe, expect, spyOn, test } from "bun:test";
import type { AccessRequest, DeviceAccess, Event, LibraryAccess, SetDeviceAccessOutput } from "@wingdrive/ts-client/generated/types";
import { CODE, device, library, libraryAccess, member, phone, request, wantsToManage } from "../../__fixtures__/access";
import { changeAppState, platform, screen, screenQueryClient } from "../../__fixtures__/screenTest";
import { coreQuery, mutateAsync, queries, registerScreenTest, subscribeFiltered, unsubscribe } from "../../__fixtures__/screenClient";
import { drop } from "../../__fixtures__/wingdrop";
import { storage } from "../../stores/__fixtures__/asyncStorage";
import { useAccessStore } from "../../stores/access";
import { useQuestionStore } from "../../stores/questions";
import { useWingdropStore } from "../../stores/wingdrop";

registerScreenTest();

const { DeviceChoice } = await import("./DeviceChoice");
const { AccessGate } = await import("./AccessGate");
const { useLibrariesAccess } = await import("./useAccess");
const { WingdropGate } = await import("../wingdrop/WingdropGate");

const QUESTION = "What may this device see?";
const EVERYTHING = "Everything. This is my device. Every library of this phone, also one that you add later. It can add, change and delete files.";
const CHOOSE = "Only what I choose. You pick the libraries, and what it may do in each one.";
const NOTHING = "Nothing, only Wingdrop. It sees no library. It can still offer you files, and you answer each time.";

function core({ devices = [], requests = [], libraries = [] }: {
	devices?: DeviceAccess[];
	requests?: AccessRequest[];
	libraries?: LibraryAccess[];
}) {
	queries.set("access.devices", { data: devices });
	queries.set("access.requests", { data: requests });
	queries.set("libraries.list", { data: libraries.map(({ library_id, library_name }) => ({ id: library_id, name: library_name })) });
	coreQuery.mockImplementation(async (_method, input) =>
		libraries.find(({ library_id }) => library_id === (input as { library_id: string }).library_id),
	);
}

let librariesLoaded = false;
function Probe() {
	const { loaded } = useLibrariesAccess();
	useEffect(() => { librariesLoaded = loaded; });
	return null;
}

async function show() {
	await screen.render(<><WingdropGate /><AccessGate /><Probe /></>);
	// The real client hook reads who may use each library, one by one.
	const deadline = Date.now() + 2000;
	while (!librariesLoaded) {
		if (Date.now() > deadline) throw new Error("The libraries were not read");
		await act(async () => Bun.sleep(1));
	}
}
/** The core's lists changed, and the app read them again. */
const reread = (state: Parameters<typeof core>[0]) => {
	core(state);
	return show();
};
const answers = (output: Partial<SetDeviceAccessOutput> & Pick<SetDeviceAccessOutput, "access">) =>
	mutateAsync.mockResolvedValue({ unchanged: [], ...output });
const dialogs = () => document.querySelectorAll('[role="dialog"]').length;

beforeEach(() => {
	librariesLoaded = false;
	storage.clear();
	useAccessStore.setState({ told: true, quiet: [], asked: [], later: [] });
	useQuestionStore.setState({ waiting: {}, current: null });
	useWingdropStore.getState().reset();
});

describe("all libraries with view access", () => {
	const access = device("Desk", { choice: { everything: "viewer" } });
	const view = "Everything, but only to view. It can view all libraries on this phone, including ones you add later.";

	test("selecting the same answer again keeps it read-only", async () => {
		await screen.render(<DeviceChoice access={access} onClose={() => {}} />);
		expect(screen.button(view).getAttribute("aria-checked")).toBe("true");
		expect(screen.text()).not.toContain("delete files");
		await screen.press(CHOOSE);
		await screen.press(view);
		answers({ access });
		await screen.press("Save");
		expect(mutateAsync).toHaveBeenCalledWith("access.set_device", {
			device_id: "desk", choice: { type: "everything", role: "viewer" },
		});
	});

	test("editing requires a separate choice and explains what it allows", async () => {
		await screen.render(<DeviceChoice access={access} onClose={() => {}} />);
		await screen.press("Desk: Can edit");
		expect(screen.button(EVERYTHING).getAttribute("aria-checked")).toBe("true");
		answers({ access: device("Desk", { choice: { everything: "editor" } }) });
		await screen.press("Save");
		expect(mutateAsync).toHaveBeenCalledWith("access.set_device", {
			device_id: "desk", choice: { type: "everything", role: "editor" },
		});
	});
});

describe("the question about a new device", () => {
	test("selects nothing, sends nothing when it is closed, and does not come back by itself", async () => {
		core({ devices: [device("Desk")] });
		await show();
		expect(screen.text()).toContain(QUESTION);
		expect(screen.text()).toContain("Desk");
		for (const label of [EVERYTHING, CHOOSE, NOTHING]) expect(screen.button(label).getAttribute("aria-checked")).toBe("false");
		expect(screen.button("Save").getAttribute("aria-disabled")).toBe("true");
		expect(screen.text()).toContain("Without an answer, this device gets nothing more.");

		await screen.press("Decide later");
		expect(dialogs()).toBe(0);
		expect(mutateAsync).not.toHaveBeenCalled();
		expect(JSON.parse(storage.get("wingdrive-access") ?? "{}").state).toEqual({ told: true, quiet: ["desk"] });
		await screen.unmount();
		await show();
		expect(dialogs()).toBe(0);
	});

	test("the safe choice has no danger color, and says what the person gets wrong", async () => {
		core({ devices: [device("Desk", { libraries: [library("Photos", { role: "editor", every_paired_device: "editor" })] })] });
		await show();
		expect(screen.button(NOTHING).outerHTML).not.toContain("status-error");
		expect(screen.text()).toContain("It already has access to: Photos.");
		await screen.press(CHOOSE);
		expect(screen.text()).toContain("“Only what I choose” does not take away what “Every paired device” gives.");
		expect(screen.text()).toContain("Every paired device can edit this library.");
		expect(screen.text()).toContain("A device keeps what it already copied, also after its access ends.");
		await screen.press(NOTHING);
		expect(screen.text()).toContain("It then stops exchanging changes with this phone in: Photos.");
	});

	test("sends the picked libraries with their role, and shows what the core gave back", async () => {
		core({ devices: [device("Desk", { libraries: [library("Papers"), library("Photos", { manager_name: "Pocket" })] })] });
		await show();
		await screen.press(CHOOSE);
		expect(screen.button("Papers: No access").getAttribute("aria-checked")).toBe("true");
		await screen.press("Papers: Can edit");
		// Nobody manages it yet, so the person hears what it means before the first access.
		expect(screen.text()).toContain("This phone then manages: Papers. If it breaks or is lost,");
		await screen.press("Papers: Can view");

		// The core answers something else than what was pressed.
		const access = device("Desk", { choice: "chosen", libraries: [library("Papers", { role: "editor", given: "viewer", every_paired_device: "editor" })] });
		answers({ access, unchanged: [{
			library_id: "papers", library_name: "Papers", cause: { type: "every_paired_device", role: "editor" }, reason: "In this library every paired device",
		}] });
		await screen.press("Save");
		expect(mutateAsync).toHaveBeenCalledWith("access.set_device", {
			device_id: "desk", choice: { type: "libraries", libraries: [{ library_id: "papers", role: "viewer" }] },
		});
		const text = screen.text();
		expect(text).toContain("Saved for Desk");
		expect(text).toContain("These stay as they were");
		expect(text).toContain("Every paired device can edit this library. Turn that off in the library, or choose “Nothing, only Wingdrop”.");
		expect(text).toContain("You gave less. Every paired device has this here, and the larger one counts.");
		expect(text).not.toContain("In this library every paired device");
		expect(text).not.toContain("Can view");

		await reread({ devices: [access] });
		expect(screen.text()).toContain("Saved for Desk");
		await screen.press("Done");
		expect(dialogs()).toBe(0);
	});

	test("a failed answer says so and stays open, without an answer on screen", async () => {
		core({ devices: [device("Desk")] });
		await show();
		await screen.press(EVERYTHING);
		mutateAsync.mockRejectedValueOnce(new Error("Device 0000 not found"));
		await screen.press("Save");
		expect(screen.text()).toContain("This device is no longer paired with this phone.");
		expect(screen.text()).not.toContain("Saved for Desk");
		await screen.press("Decide later");
		expect(dialogs()).toBe(0);
	});

	test("a device that another one introduced is asked about, and unpairing takes the question away", async () => {
		core({});
		await show();
		await reread({ devices: [device("Server", { introduced: true })] });
		expect(screen.text()).toContain("Another device introduced it. It sees nothing before you answer.");
		await reread({ devices: [] });
		expect(dialogs()).toBe(0);
	});

	test("a device that is paired again is asked about again", async () => {
		useAccessStore.setState({ quiet: ["desk"] });
		core({ devices: [device("Desk")] });
		await show();
		expect(dialogs()).toBe(0);
		await reread({ devices: [] });
		await reread({ devices: [device("Desk")] });
		expect(screen.text()).toContain(QUESTION);
	});

	test("asks after a pairing also when single libraries are still open to the device", async () => {
		const kept = device("Desk", { libraries: [library("Photos", { role: "viewer", given: "viewer", manager_name: "Pocket" })] });
		core({ devices: [kept] });
		await show();
		expect(dialogs()).toBe(0);
		await act(async () => useAccessStore.getState().ask(["desk"]));
		expect(screen.button("Photos: Can view").getAttribute("aria-checked")).toBe("true");
		answers({ access: { ...kept, choice: "chosen" } });
		await screen.press("Save");
		expect(mutateAsync).toHaveBeenCalledWith("access.set_device", {
			device_id: "desk", choice: { type: "libraries", libraries: [{ library_id: "photos", role: "viewer" }] },
		});
	});
});

describe("the question about a manager", () => {
	const title = "Desk wants to manage this library";

	test("shows the digits in groups and as single ones for screen readers, and what a yes means", async () => {
		core({ requests: [wantsToManage("1")] });
		await show();
		const text = screen.text();
		expect(text).toContain(title);
		expect(text).toContain("Photos");
		for (const digits of CODE.split(" ")) expect(text).toContain(digits);
		expect(document.querySelector('[aria-label="Code: 0 4 1 7 9 2 8 3 5 5 6 0"]')).not.toBeNull();
		expect(text).toContain("If Desk breaks or is lost, the access stays as it is and nobody can change it.");
		expect(text).toContain("Your files stay readable on this phone. Changes travel after the answer.");
		expect(text).not.toContain("Another device manages this library so far.");
		await reread({ requests: [wantsToManage("2", "Photos", true)] });
		expect(screen.text()).toContain("Another device manages this library so far. Desk takes its place when you accept.");
	});

	test("after a yes it shows what the library says, until the manager lets this phone in", async () => {
		core({ requests: [wantsToManage("1")] });
		await show();
		queries.set("access.library", { data: libraryAccess("Photos", { manager_name: "Desk" }) });
		await screen.press("Accept");
		expect(mutateAsync).toHaveBeenCalledWith("access.answer_request", { request_id: "1", accept: true });
		await reread({});
		expect(screen.text()).toContain("Desk manages this library");
		expect(screen.text()).toContain("Desk still has to confirm this phone.");
		queries.set("access.library", { data: libraryAccess("Photos", { manager_name: "Desk", devices: [phone({ role: "editor" })] }) });
		await show();
		expect(screen.text()).toContain("This phone: Can edit");
		expect(screen.text()).not.toContain("still has to confirm");
		await screen.press("Done");
		expect(dialogs()).toBe(0);
	});

	test("a no is sent, and putting it aside sends nothing", async () => {
		core({ requests: [wantsToManage("1"), wantsToManage("2", "Papers")] });
		await show();
		await screen.press("Decide later");
		expect(mutateAsync).not.toHaveBeenCalled();
		expect(screen.text()).toContain("Papers");
		await screen.press("Refuse");
		expect(mutateAsync).toHaveBeenCalledWith("access.answer_request", { request_id: "2", accept: false });
	});

	test("a question that is gone elsewhere says so and can be closed", async () => {
		core({ requests: [wantsToManage("1")] });
		await show();
		mutateAsync.mockRejectedValueOnce(new Error("Permission denied for action 'access': This request is no longer open"));
		await screen.press("Accept");
		expect(screen.text()).toContain("This question is no longer open.");
		await reread({});
		await screen.press("Decide later");
		expect(dialogs()).toBe(0);
	});

	test("a library from an introduced device is a question too", async () => {
		core({ requests: [request("1", { type: "library", library_id: "home", library_name: "Home" }, "Server")] });
		await show();
		expect(screen.text()).toContain("Server wants to put a library on this phone");
		expect(screen.text()).toContain("Server sees nothing of your own libraries.");
		await screen.press("Accept");
		expect(screen.text()).toContain("Home is on this phone now");
	});
});

describe("the queue", () => {
	test("no question covers a Wingdrop that is being answered, and the next one says how many follow", async () => {
		queries.set("network.wingdrop.incoming", { data: [drop("offer")] });
		core({ devices: [device("Desk")], requests: [wantsToManage("1")] });
		await show();
		expect(dialogs()).toBe(1);
		expect(screen.text()).toContain("Desk wants to send you files");
		expect(screen.text()).not.toContain(QUESTION);
		await screen.press("Decide later");
		expect(dialogs()).toBe(1);
		expect(screen.text()).toContain(QUESTION);
		expect(screen.text()).toContain("1 more question comes after this one");
		await screen.press("Decide later");
		expect(screen.text()).toContain("Desk wants to manage this library");
		expect(screen.text()).not.toContain("after this one");
	});

	test("a Wingdrop that arrives during a question waits for its turn, on iOS too", async () => {
		platform.OS = "ios";
		core({ devices: [device("Desk")] });
		await show();
		await screen.press(CHOOSE);
		queries.set("network.wingdrop.incoming", { data: [drop("offer")] });
		await show();
		expect(dialogs()).toBe(1);
		expect(screen.button(CHOOSE).getAttribute("aria-checked")).toBe("true");
		await screen.press("Decide later");
		expect(screen.text()).toContain("Desk wants to send you files");
	});
});

describe("after the update", () => {
	const before = [device("Tablet"), device("Desk"), device("Server", { libraries: [] })];
	const libraries = [libraryAccess("Photos", { devices: [phone(), member("Desk")] })];
	const updated = () => useAccessStore.setState({ told: false });
	const tell = "Paired devices see only what you choose";

	test("names once the devices that lost their access, and not those that a library lists", async () => {
		updated();
		core({ devices: before, libraries });
		await show();
		expect(screen.text()).toContain(tell);
		expect(screen.text()).toContain("Tablet");
		expect(screen.text()).toContain("Server");
		expect(screen.text()).not.toContain("Desk");
		await screen.press("Leave it so");
		expect(dialogs()).toBe(0);
		expect(mutateAsync).not.toHaveBeenCalled();
		await screen.unmount();
		await show();
		expect(dialogs()).toBe(0);
	});

	test("its button opens the choice for each of them, one after the other", async () => {
		updated();
		core({ devices: before, libraries });
		await show();
		await screen.press("Choose what they see");
		expect(screen.text()).toContain(QUESTION);
		expect(screen.text()).toContain("Tablet");
		await screen.press("Decide later");
		expect(screen.text()).toContain("Server");
		await screen.press("Decide later");
		expect(dialogs()).toBe(0);
	});

	test("a new phone hears nothing of it, and asks about its first device", async () => {
		updated();
		core({});
		await show();
		expect(useAccessStore.getState().told).toBe(true);
		await reread({ devices: [device("Desk")] });
		expect(screen.text()).not.toContain(tell);
		expect(screen.text()).toContain(QUESTION);
	});

	test("says nothing while the devices or the libraries are not read", async () => {
		updated();
		core({ devices: before, libraries });
		queries.set("access.devices", { error: new Error("Networking not initialized") });
		await show();
		expect(dialogs()).toBe(0);
		expect(useAccessStore.getState().told).toBe(false);
	});
});

describe("staying right without a reload", () => {
	const emit = (event: Event) =>
		act(async () => {
			for (const [filter, listener] of subscribeFiltered.mock.calls) {
				if ((filter as { event_types: string[] }).event_types.includes("AccessChanged")) listener(event);
			}
		});
	const change = (resource_type: string): Event => ({ ResourceChanged: { resource_type, resource: {}, metadata: null } });

	test("reads the answers again for each event that changes them and on return to the app", async () => {
		core({});
		await show();
		const refresh = spyOn(screenQueryClient, "invalidateQueries");
		try {
			const read = () => {
				const methods = refresh.mock.calls.map(([filters]) => filters?.queryKey?.[1]).filter((name) => String(name).startsWith("access."));
				refresh.mockClear();
				return methods;
			};
			const all = ["access.devices", "access.library", "access.requests"];
			for (const event of [
				{ AccessChanged: { library_id: "photos", device_id: null } },
				{ AccessRequested: { request: wantsToManage("1") } },
				{ PairedDevicesChanged: { device_id: null } },
				"Refresh",
			] as Event[]) {
				await emit(event);
				expect(read()).toEqual(all);
			}
			await emit(change("device"));
			expect(read()).toEqual(["access.library"]);
			await emit(change("file"));
			expect(read()).toEqual([]);
			await changeAppState("background");
			expect(read()).toEqual([]);
			await changeAppState("active");
			expect(read()).toEqual(all);
		} finally {
			refresh.mockRestore();
		}
	});

	test("ends its subscription, also one that arrives after the gate is gone", async () => {
		core({});
		await screen.render(<AccessGate />);
		await screen.unmount();
		expect(unsubscribe).toHaveBeenCalledTimes(1);
		const late = Promise.withResolvers<typeof unsubscribe>();
		subscribeFiltered.mockImplementationOnce(() => late.promise);
		await screen.render(<AccessGate />);
		await screen.unmount();
		await act(async () => late.resolve(unsubscribe));
		expect(unsubscribe).toHaveBeenCalledTimes(2);
	});

	test("an older core without these operations shows no question and no error", async () => {
		core({});
		for (const method of ["access.devices", "access.requests"]) {
			queries.set(method, { error: new Error(`Unknown method: query:${method}`) });
		}
		await show();
		expect(screen.text()).toBe("");
	});
});
