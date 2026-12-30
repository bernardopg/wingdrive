import { act } from "react";
import { beforeEach, describe, expect, test } from "bun:test";
import type { LibraryAccess } from "@wingdrive/ts-client/generated/types";
import { CODE, library, libraryAccess, device, member, phone, wantsToManage } from "../../__fixtures__/access";
import { alert, router, screen, screenQueryClient, setRouteParams } from "../../__fixtures__/screenTest";
import { mutateAsync, queries, refetch, registerScreenTest } from "../../__fixtures__/screenClient";
import { useAccessStore } from "../../stores/access";

registerScreenTest();

const { LibraryAccessScreen } = await import("./LibraryAccessScreen");
const { ManageLibraryScreen } = await import("./ManageLibraryScreen");
const { DeviceAccessScreen } = await import("./DeviceAccessScreen");

const NOBODY = "If this phone breaks or is lost, the access stays as it is and nobody can change it.";
const UNPAIRED = "Not paired with this phone, so it cannot be confirmed here. Pair it first.";
const readable = "Your files stay readable on this phone. Changes travel after the answer.";

const now = (access: LibraryAccess) => queries.set("access.library", { data: access });
const managed = (fields: Partial<LibraryAccess> = {}) =>
	libraryAccess("Photos", { manager_name: "Pocket", managed_here: true, code: CODE, ...fields });

beforeEach(() => {
	setRouteParams({ id: "photos" });
	queries.set("network.status", { data: { running: true } });
	useAccessStore.setState({ later: [] });
});

describe("who may use a library", () => {
	const show = () => screen.render(<LibraryAccessScreen />);

	test("tells loading, failing, an older core and a stale state apart", async () => {
		await show();
		expect(document.querySelector('[role="progressbar"]')).not.toBeNull();
		queries.set("access.library", { error: new Error("Internal error: This library is not open") });
		await show();
		expect(screen.text()).toContain("This library is not open on this phone.");
		await screen.press("Retry");
		expect(refetch).toHaveBeenCalled();
		queries.set("access.library", { error: new Error("Unknown method: query:access.library") });
		await show();
		expect(screen.text()).toContain("WingDrive needs an update before it can show who may see what.");
		expect(screen.text()).not.toContain("Retry");
		queries.set("access.library", { data: managed(), error: new Error("Busy") });
		await show();
		expect(screen.statuses()[0]).toEqual({ severity: "warning", label: "Could not refresh. This is the last known state." });
	});

	test("a library that waits is a question and no error, and its files stay readable", async () => {
		now(libraryAccess("Photos"));
		await show();
		const text = screen.text();
		expect(text).toContain("Waiting for your answer");
		expect(text).toContain("nobody manages it yet");
		expect(text).toContain(readable);
		expect(screen.statuses()).toEqual([]);
		expect(screen.switch("Every paired device").disabled).toBe(true);
		expect(text).toContain("First say who manages this library.");
		await screen.press("Manage it on this phone");
		expect(router.push).toHaveBeenCalledWith({ pathname: "/manage-library", params: { id: "photos" } });
	});

	test("brings back the question of a manager that was put aside", async () => {
		now(libraryAccess("Photos"));
		queries.set("access.requests", { data: [wantsToManage("other", "Papers"), wantsToManage("1")] });
		useAccessStore.setState({ later: ["1", "other"] });
		await show();
		expect(screen.text()).not.toContain("Manage it on this phone");
		await screen.press("Answer Desk");
		expect(useAccessStore.getState().later).toEqual(["other"]);
	});

	test("the manager sees the code, the warning, and opens a device to change it", async () => {
		now(managed({ devices: [phone({ role: "manager" }), member("Desk", { role: "editor" }), member("Tablet"), member("Server", { paired: false }), member("Laptop", { device_id: null, joined_at: null, kind: null, paired: false, role: "viewer" })] }));
		await show();
		const text = screen.text();
		for (const part of ["This phone manages this library", ...CODE.split(" "), NOBODY, "Pocket · This phone", "Can edit", "No access"]) {
			expect(text).toContain(part);
		}
		expect(text).toContain("It has access and has not joined yet.");
		// Only "Server" is registered without a pairing.
		expect(text.split(UNPAIRED)).toHaveLength(2);
		await screen.press("Desk");
		expect(router.push).toHaveBeenCalledWith({ pathname: "/device-access", params: { id: "desk" } });
		await screen.press("Pair Server");
		expect(screen.text()).toContain("Generate Pairing Code");
	});

	test("a device that every paired device covers is not shown without access, and one with \"nothing\" is", async () => {
		now(managed({ every_paired_device: "editor", devices: [phone({ role: "manager" }), member("Desk"), member("Tablet")] }));
		queries.set("access.devices", { data: [
			device("Desk", { libraries: [library("Photos", { role: "editor", every_paired_device: "editor", manager_name: "Pocket" })] }),
			device("Tablet", { choice: "nothing", libraries: [library("Photos", { manager_name: "Pocket" })] }),
		] });
		await show();
		expect(screen.text()).toMatch(/Desk.*Can editEvery paired device has this here.*Tablet.*No access/);
	});

	test("a phone without networking does not call its devices unpaired", async () => {
		queries.set("network.status", { data: { running: false } });
		now(managed({ devices: [phone(), member("Desk", { paired: false })] }));
		await show();
		expect(screen.text()).toContain("Networking is off on this phone");
		expect(screen.text()).not.toContain(UNPAIRED);
	});

	test("follows another manager, and waits until that one confirmed this phone", async () => {
		now(libraryAccess("Photos", { manager_name: "Desk", code: CODE, every_paired_device: "editor" }));
		await show();
		expect(screen.text()).toContain("Waiting for Desk");
		expect(screen.text()).toContain("Desk still has to confirm this phone.");
		expect(screen.text()).toContain("Desk manages this library. Change it there.");
		expect(screen.switch("Every paired device").checked).toBe(true);
		now(libraryAccess("Photos", { manager_name: "Desk", code: CODE, devices: [phone({ role: "editor" }), member("Desk", { role: "manager" })] }));
		await show();
		expect(screen.text()).not.toContain("Waiting for");
		expect(screen.text()).toContain("Manages this library");
	});

	test("a library that only this phone has says when the phone becomes its manager", async () => {
		now(libraryAccess("Photos", { devices: [phone()] }));
		await show();
		expect(screen.text()).toContain("This phone becomes its manager when you first give a device access.");
		expect(screen.text()).toContain("nobody can change it.");
		expect(screen.switch("Every paired device").disabled).toBe(false);
	});

	test("the switch starts with the smaller role and shows what the core has, not what was pressed", async () => {
		now(managed());
		await show();
		const access = managed({ every_paired_device: "viewer" });
		mutateAsync.mockResolvedValueOnce(access);
		await screen.toggle("Every paired device");
		expect(mutateAsync).toHaveBeenCalledWith("access.set_every_paired_device", { library_id: "photos", role: "viewer" });
		// Until the core's answer is read, the switch stays as it was.
		expect(screen.switch("Every paired device").checked).toBe(false);
		expect(screenQueryClient.getQueryData<LibraryAccess>(["core", "access.library", { library_id: "photos" }])).toEqual(access);

		now(access);
		await show();
		await screen.press("Every paired device: Can edit");
		expect(mutateAsync).toHaveBeenLastCalledWith("access.set_every_paired_device", { library_id: "photos", role: "editor" });
		expect(screen.button("Every paired device: Can view").getAttribute("aria-checked")).toBe("true");

		mutateAsync.mockRejectedValueOnce(new Error("Only the computer that manages this library can change who has access: Desk"));
		await screen.toggle("Every paired device");
		expect(mutateAsync).toHaveBeenLastCalledWith("access.set_every_paired_device", { library_id: "photos", role: null });
		expect(alert).toHaveBeenCalledWith("Could not change the access", "Another device manages this library. Change it there.");
		expect(screen.switch("Every paired device").checked).toBe(true);
	});

	test("goes back to the settings when nothing is behind it", async () => {
		now(managed());
		router.canGoBack.mockReturnValue(false);
		await show();
		await screen.press("Go back");
		expect(router.replace).toHaveBeenCalledWith("/settings");
	});
});

describe("making this phone the manager", () => {
	const show = () => screen.render(<ManageLibraryScreen />);
	const joined = new Date("2026-03-04T12:00:00Z").toLocaleDateString(undefined, { dateStyle: "medium" });
	const box = (name: string) => screen.button(`${name}, Desktop · Joined on ${joined}`);
	const press = (node: HTMLElement) => act(async () => node.click());
	const SUBMIT = "Let this phone manage the library";

	beforeEach(() => now(libraryAccess("Photos", { devices: [phone(), member("Desk"), member("Tablet"), member("Server", { paired: false })] })));

	test("selects nothing, warns first, and sends only what was picked", async () => {
		await show();
		expect(screen.text()).toContain(NOBODY);
		expect(screen.text()).toContain("Selected: 0 of 3");
		for (const name of ["Desk", "Tablet"]) expect(box(name).getAttribute("aria-checked")).toBe("false");
		await press(box("Desk"));
		expect(box("Desk").getAttribute("aria-checked")).toBe("true");
		await screen.press("Desk: Can view");
		await press(box("Tablet"));
		await press(box("Tablet"));
		expect(screen.text()).toContain("Selected: 1 of 3");
		mutateAsync.mockResolvedValueOnce(managed());
		await screen.press(SUBMIT);
		expect(mutateAsync).toHaveBeenCalledWith("access.manage_library", { library_id: "photos", devices: [{ device_id: "desk", role: "viewer" }] });
		expect(router.back).toHaveBeenCalledTimes(1);
	});

	test("\"These are all mine\" selects what is on screen, without a device that is not paired", async () => {
		await show();
		expect(screen.text()).toContain(UNPAIRED);
		await press(box("Tablet"));
		await screen.press("Tablet: Can view");
		await screen.press("These are all mine");
		expect(mutateAsync).not.toHaveBeenCalled();
		expect(screen.text()).toContain("Selected: 2 of 3");
		// A device that registers itself now was never on screen, and is not confirmed.
		mutateAsync.mockResolvedValueOnce(managed());
		await screen.press(SUBMIT);
		expect(mutateAsync).toHaveBeenCalledWith("access.manage_library", {
			library_id: "photos", devices: [{ device_id: "desk", role: "editor" }, { device_id: "tablet", role: "viewer" }],
		});
	});

	test("a device that lost its pairing meanwhile is not sent", async () => {
		await show();
		await screen.press("These are all mine");
		now(libraryAccess("Photos", { devices: [phone(), member("Desk"), member("Tablet", { paired: false })] }));
		await show();
		expect(screen.text()).toContain("Selected: 1 of 2");
		await screen.press("Pair Tablet");
		expect(screen.text()).toContain("Generate Pairing Code");
	});

	test("another manager that came first is said, and nothing is claimed", async () => {
		await show();
		mutateAsync.mockRejectedValueOnce(new Error("Only the computer that manages this library can change who has access: Desk"));
		await screen.press(SUBMIT);
		expect(screen.text()).toContain("Another device manages this library. Change it there.");
		expect(router.back).not.toHaveBeenCalled();
		now(libraryAccess("Photos", { manager_name: "Desk" }));
		await show();
		expect(screen.text()).toContain("Desk manages this library");
		expect(screen.text()).not.toContain(SUBMIT);
		await screen.press("Who may use this library");
		expect(router.replace).toHaveBeenCalledWith({ pathname: "/library-access", params: { id: "photos" } });
	});

	test("does nothing without networking, and says why", async () => {
		queries.set("network.status", { data: { running: false } });
		await show();
		expect(screen.text()).toContain("Networking is off on this phone");
		expect(screen.text()).not.toContain("These are all mine");
		expect(screen.text()).not.toContain(UNPAIRED);
		expect(screen.button(SUBMIT).getAttribute("aria-disabled")).toBe("true");
	});

	test("shows loading, an error, and a library that no other device has", async () => {
		queries.delete("access.library");
		await show();
		expect(document.querySelector('[role="progressbar"]')).not.toBeNull();
		queries.set("access.library", { error: new Error("Busy") });
		await show();
		expect(screen.text()).toContain("Busy");
		now(libraryAccess("Photos", { devices: [phone()] }));
		await show();
		expect(screen.text()).toContain("No other device has this library.");
		now(managed());
		await show();
		expect(screen.text()).toContain("This phone manages this library");
	});
});

describe("changing what a device may see", () => {
	const show = () => screen.render(<DeviceAccessScreen />);
	beforeEach(() => setRouteParams({ id: "desk" }));

	test("starts with the answer in force, and saves only a change", async () => {
		const access = device("Desk", { choice: "chosen", libraries: [library("Photos", { role: "viewer", given: "viewer", manager_name: "Pocket" }), library("Home", { role: "editor", given: "editor", can_change: false, manager_name: "Server" })] });
		queries.set("access.devices", { data: [access] });
		await show();
		expect(screen.button("Save").getAttribute("aria-disabled")).toBe("true");
		expect(screen.button("Photos: Can view").getAttribute("aria-checked")).toBe("true");
		expect(screen.text()).toContain("Server manages this library. Change it there.");
		expect(screen.text()).not.toContain("Decide later");
		await screen.press("Photos: No access");
		mutateAsync.mockResolvedValueOnce({ access: { ...access, libraries: [] }, unchanged: [] });
		await screen.press("Save");
		expect(mutateAsync).toHaveBeenCalledWith("access.set_device", {
			device_id: "desk", choice: { type: "libraries", libraries: [{ library_id: "home", role: "editor" }] },
		});
		expect(screen.text()).toContain("It sees no library now.");
		await screen.press("Done");
		expect(router.back).toHaveBeenCalledTimes(1);
	});

	test("tells loading, no networking, an older core and a device that is gone apart", async () => {
		await show();
		expect(document.querySelector('[role="progressbar"]')).not.toBeNull();
		queries.set("access.devices", { error: new Error("Internal error: Networking not initialized") });
		await show();
		expect(screen.text()).toContain("Networking is off on this phone. Turn it on in Settings, then start WingDrive again.");
		queries.set("access.devices", { error: new Error("Unknown method: query:access.devices") });
		await show();
		expect(screen.text()).toContain("WingDrive needs an update before it can show who may see what.");
		queries.set("access.devices", { data: [device("Tablet")] });
		await show();
		expect(screen.text()).toContain("This device is no longer paired");
		router.canGoBack.mockReturnValue(false);
		await screen.press("Go back");
		expect(router.replace).toHaveBeenCalledWith("/network");
	});

	test("a phone with no open library can still answer", async () => {
		queries.set("access.devices", { data: [device("Desk", { libraries: [] })] });
		await show();
		await screen.press("Only what I choose. You pick the libraries, and what it may do in each one.");
		expect(screen.text()).toContain("This phone has no open library.");
	});
});
