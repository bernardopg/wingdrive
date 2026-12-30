import { act } from "react";
import { describe, expect, spyOn, test } from "bun:test";
import type { Device, Event, Location, Volume } from "@wingdrive/ts-client";
import { alert, router, screen } from "../../../__fixtures__/screenTest";
import { registerScreenTest,
	execute, mutateAsync, queries, queryNormalized, subscribeFiltered, unsubscribe,
} from "../../../__fixtures__/screenClient";
import { useVolumeIndexingStore } from "../../../stores/volumeIndexingStore";

registerScreenTest();

const { DevicePanel } = await import("./DevicePanel");

const phone = {
	id: "phone",
	slug: "test-phone",
	name: "Test phone",
	os: "Android",
	cpu_model: "Test CPU",
	cpu_cores_physical: 4,
	cpu_cores_logical: 8,
	memory_total_bytes: 2 ** 31,
} satisfies Partial<Device>;

const volume = {
	id: "card",
	device_id: phone.id,
	name: "Camera media",
	fingerprint: "card-fingerprint",
	mount_type: "External",
	volume_type: "External",
	file_system: "ExFAT",
	disk_type: "SSD",
	is_mounted: true,
	is_user_visible: true,
	is_tracked: false,
	total_capacity: 2 ** 30,
	available_space: 2 ** 29,
	total_files: 3,
} satisfies Partial<Volume>;

const camera = {
	id: "camera",
	name: "Camera roll",
	wing_path: { Physical: { device_slug: phone.slug, path: "/DCIM" } },
} satisfies Partial<Location>;

function storage(tracked = false) {
	queries.set("volumes.list", {
		data: { volumes: [
			{ ...volume, is_tracked: tracked },
			{ ...volume, id: "hidden", name: "System partition", is_user_visible: false },
		] },
	});
	queries.set("devices.list", { data: [phone] });
	queries.set("locations.list", { data: { locations: [camera] } });
}

describe("device storage panel", () => {
	test("shows loading and empty states and requests offline devices", async () => {
		queries.set("volumes.list", { isLoading: true });
		await screen.render(<DevicePanel />);
		expect(screen.text()).toContain("Loading volumes...");
		expect(queryNormalized).toHaveBeenCalledWith({
			query: "devices.list",
			input: { include_offline: true, include_details: false },
			resourceType: "device",
		});

		queries.clear();
		await screen.render(<DevicePanel />);
		expect(screen.text()).toContain("No devices detected");
		expect(screen.text()).not.toContain("Loading volumes...");

		queries.set("devices.list", { data: [phone] });
		await screen.render(<DevicePanel />);
		expect(screen.text()).toContain("No volumes");
	});

	test("groups visible storage by device and opens a location in the Explorer", async () => {
		storage();
		await screen.render(<DevicePanel />);
		for (const text of ["Test phone", "1 volume • Disconnected", "Test CPU", "8C",
			"2.0 GB", "Camera media", "3 files", "512.0 MB free"]) {
			expect(screen.text()).toContain(text);
		}
		expect(screen.text()).not.toContain("System partition");

		await screen.press("Camera roll");
		expect(router.push).toHaveBeenLastCalledWith({
			pathname: "/explorer",
			params: { type: "path", path: JSON.stringify(camera.wing_path), title: "Camera roll" },
		});
	});

	test("shows the disk type that the user chose instead of the detected one", async () => {
		storage();
		await screen.render(<DevicePanel />);
		expect(screen.text()).toContain("SSD");
		queries.set("volumes.list", { data: { volumes: [{ ...volume, user_class: "HDD" }] } });
		await screen.render(<DevicePanel />);
		expect(screen.text()).toContain("HDD");
		expect(screen.text()).not.toContain("SSD");
	});

	test("shows the signals behind the disk type and sends the choice of the user", async () => {
		const card = {
			...volume, is_tracked: true, disk_type: "HDD",
			class_evidence: { confidence: "Low", signals: [
				{ type: "UsbBridge" }, { type: "Probe", read_us: 460, write_us: 9600, spread: false },
			] },
		} satisfies Partial<Volume>;
		const show = async (change: Partial<Volume>, device: Partial<Device>) => {
			queries.set("volumes.list", { data: { volumes: [{ ...card, ...change }] } });
			queries.set("devices.list", { data: [{ ...phone, ...device }] });
			await screen.render(<DevicePanel />);
		};
		await show({}, { is_current: true });
		expect(screen.text()).toContain("HDD · Low confidence");
		await screen.press("⋮");
		expect(screen.text()).not.toContain("Connected by USB");
		await screen.press("Disk Type");
		expect(screen.text()).toContain("Connected by USB: the adapter can hide the disk");
		expect(screen.text()).toContain("Measured: 460 µs for a random read in a new file, 9600 µs for a flushed write");

		await screen.press("SSD");
		expect(mutateAsync).toHaveBeenLastCalledWith("volumes.set_class", { volume_id: volume.id, class: "SSD" });
		const calls = mutateAsync.mock.calls.length;
		await screen.press("Automatic");
		expect(mutateAsync).toHaveBeenCalledTimes(calls);

		await show({ user_class: "SSD" }, { is_current: true });
		expect(screen.text()).toContain("SSD · Set by you");
		expect(screen.text()).toContain("WingDrive detects: HDD");
		mutateAsync.mockRejectedValueOnce(new Error("The library is locked"));
		await screen.press("Automatic");
		expect(mutateAsync).toHaveBeenLastCalledWith("volumes.set_class", { volume_id: volume.id, class: null });
		expect(alert).toHaveBeenLastCalledWith("Could not save the disk type", "Error: The library is locked");

		// Only the device with the disk can choose, and only for a volume in the library.
		await show({ user_class: "SSD", disk_type: "Unknown" }, { is_current: false });
		expect(screen.text()).toContain("WingDrive cannot tell what this disk is.");
		expect(screen.text()).toContain("Choose the type on the device that has this disk.");
		expect(screen.text()).not.toContain("Automatic");
		await show({ is_tracked: false, class_evidence: undefined }, { is_current: true });
		expect(screen.text()).toContain("Track this volume to choose its type.");
		expect(screen.text()).toContain("There is no information about this disk.");
	});

	test("the header shows the state and the route of the device and opens its details", async () => {
		storage();
		await screen.render(<DevicePanel />);
		expect(screen.statuses()).toEqual([{ severity: "offline", label: "Disconnected" }]);
		await screen.press("Test phone, Disconnected");
		expect(router.push).toHaveBeenCalledWith({ pathname: "/device", params: { id: phone.id } });
		queries.set("network.devices.list", { data: { devices: [{
			id: phone.id, name: phone.name, isConnected: true, connectionMethod: "Tailscale", health: { severity: "ok", reasons: [] },
		}] } });
		await screen.render(<DevicePanel />);
		expect(screen.statuses()).toEqual([{ severity: "ok", label: "Connected" }]);
		expect(screen.text()).toContain("Tailscale");
	});

	test("issues track and untrack mutations and closes the menu after each success", async () => {
		storage();
		await screen.render(<DevicePanel />);
		await screen.press("⋮");
		expect(screen.text()).toContain("Track Volume");
		await screen.press("Track Volume");
		expect(mutateAsync).toHaveBeenLastCalledWith("volumes.track", {
			fingerprint: volume.fingerprint, display_name: null,
		});
		expect(screen.text()).not.toContain("Track Volume");

		storage(true);
		await screen.render(<DevicePanel />);
		await screen.press("⋮");
		await screen.press("Untrack Volume");
		expect(mutateAsync).toHaveBeenLastCalledWith("volumes.untrack", { volume_id: volume.id });
		expect(screen.text()).not.toContain("Untrack Volume");
	});

	test("leaves a failed volume action open and submits indexing and ejection requests", async () => {
		storage();
		const error = new Error("Volume is busy");
		const reportError = spyOn(console, "error").mockImplementation(() => {});
		const log = spyOn(console, "log").mockImplementation(() => {});
		try {
			await screen.render(<DevicePanel />);
			await screen.press("⋮");
			mutateAsync.mockRejectedValueOnce(error);
			await screen.press("Eject");
			expect(mutateAsync).toHaveBeenLastCalledWith("volumes.eject", { fingerprint: volume.fingerprint });
			expect(reportError).toHaveBeenCalledWith("Failed to eject volume:", error);
			expect(screen.text()).toContain("Eject");

			mutateAsync.mockResolvedValueOnce({ message: "Index queued" });
			await screen.press("Index Volume");
			expect(mutateAsync).toHaveBeenLastCalledWith("volumes.index", { fingerprint: volume.fingerprint, scope: "Recursive" });
			expect(screen.text()).not.toContain("Index Volume");

			await screen.press("⋮");
			mutateAsync.mockResolvedValueOnce({ read_speed_mbps: 5, write_speed_mbps: 4 });
			await screen.press("Speed Test");
			expect(mutateAsync).toHaveBeenLastCalledWith("volumes.speed_test", { fingerprint: volume.fingerprint });
			expect(screen.text()).not.toContain("Speed Test");

			await screen.press("⋮");
			mutateAsync.mockResolvedValueOnce({ success: true });
			await screen.press("Eject");
			expect(screen.text()).not.toContain("Eject");
		} finally {
			reportError.mockRestore();
			log.mockRestore();
		}
	});

	test("updates only the matching index job, clears the progress on completion, and unsubscribes", async () => {
		storage();
		const job = { job_id: "index-card", job_type: "indexer", device_id: phone.id };
		const store = useVolumeIndexingStore.getState();
		store.setVolumeJob(volume.fingerprint, job.job_id);
		try {
			await screen.render(<DevicePanel />);
			expect(subscribeFiltered).toHaveBeenCalledWith(expect.objectContaining({
				event_types: ["JobProgress", "JobCompleted", "JobFailed", "JobCancelled", "Refresh"],
			}), expect.any(Function));
			const listener = subscribeFiltered.mock.calls[0]?.[1];
			if (!listener) throw new Error("Volume did not subscribe to job events");

			const progress = {
				...job, progress: 40, message: null,
				generic_progress: {
					percentage: 0.4, phase: "Indexing", current_path: null, message: "",
					completion: { completed: 8, total: 20, bytes_completed: 2 ** 20, total_bytes: volume.total_capacity },
					performance: { rate: 2, estimated_remaining: null, elapsed: null, error_count: 0, warning_count: 0 },
				},
			} satisfies Extract<Event, { JobProgress: unknown }>["JobProgress"];
			await act(async () => listener({ JobProgress: { ...progress, job_id: "other-index" } }));
			expect(screen.text()).not.toContain("Indexing:");
			await act(async () => listener({ JobProgress: progress }));
			expect(screen.text()).toContain("Indexing: 40.0%");
			expect(screen.text()).toContain("8 files (2/s)");
			await act(async () => listener({ JobCompleted: { ...job, output: { type: "Success" } } }));
			expect(screen.text()).not.toContain("Indexing:");
			expect(screen.text()).toContain("3 files");

			await screen.render(null);
			expect(unsubscribe).toHaveBeenCalledTimes(1);
		} finally {
			store.clearVolumeJob(volume.fingerprint);
		}
	});

	test("ends the bar of an index job whose end was lost", async () => {
		storage();
		const store = useVolumeIndexingStore.getState();
		store.setVolumeJob(volume.fingerprint, "index-card");
		try {
			await screen.render(<DevicePanel />);
			const listener = subscribeFiltered.mock.calls[0]?.[1];
			if (!listener) throw new Error("Volume did not subscribe to job events");
			const progress = { job_id: "index-card", generic_progress: { percentage: 0.4, completion: { completed: 8 } } };
			await act(async () => listener({ JobProgress: progress } as unknown as Event));
			expect(screen.text()).toContain("Indexing: 40.0%");

			execute.mockResolvedValueOnce({ status: "running" });
			await act(async () => listener("Refresh"));
			expect(screen.text()).toContain("Indexing: 40.0%");
			execute.mockRejectedValueOnce(new Error("connection lost"));
			await act(async () => listener("Refresh"));
			expect(screen.text()).toContain("Indexing: 40.0%");
			// The core does not store this job, so it answers null once the job ended.
			execute.mockResolvedValueOnce(null);
			await act(async () => listener("Refresh"));
			expect(execute).toHaveBeenCalledWith("query:jobs.info", { job_id: "index-card" });
			expect(screen.text()).not.toContain("Indexing:");
		} finally {
			store.clearVolumeJob(volume.fingerprint);
		}
	});
});
