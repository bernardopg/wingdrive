import "./setup";
import { describe, expect, it, mock } from "bun:test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import type { Event, JobListItem } from "../../generated/types";
import { WingDriveClientContext } from "../useClient";
import { useJobs } from "../useJobs";

function createFakeClient(initialJobs: any[] = []) {
	let jobs = initialJobs.map((j) => ({ ...j }));
	const listeners: Array<(event: any) => void> = [];
	const execute = mock(async (method: string, input: any) => {
		if (method === "query:jobs.list") return { jobs: jobs.map((j) => ({ ...j })) };
		if (method === "action:jobs.pause.input") return { success: true, job_id: input.job_id };
		if (method === "action:jobs.resume.input") return { success: true, job_id: input.job_id };
		if (method === "action:jobs.cancel.input") return { success: true, job_id: input.job_id };
		throw new Error(`Unexpected method: ${method}`);
	});

	const client: any = {
		getCurrentLibraryId: () => "lib-1",
		execute,
		on: () => {},
		off: () => {},
		subscribeFiltered: mock(async (_filter: any, cb: (event: any) => void) => {
			listeners.push(cb);
			return () => {
				const idx = listeners.indexOf(cb);
				if (idx >= 0) listeners.splice(idx, 1);
			};
		}),
	};

	return {
		client,
		execute,
		emit: (event: any) => listeners.forEach((l) => l(event)),
		setJobs: (next: any[]) => {
			jobs = next.map((j) => ({ ...j }));
		},
	};
}

function wrapper(client: any) {
	const qc = new QueryClient({
		defaultOptions: { queries: { retry: false, gcTime: 0 } },
	});
	return ({ children }: { children: ReactNode }) => (
		<QueryClientProvider client={qc}>
			<WingDriveClientContext.Provider value={client}>
				{children}
			</WingDriveClientContext.Provider>
		</QueryClientProvider>
	);
}

describe("useJobs", () => {
	it("loads jobs and exposes active counts", async () => {
		const { client } = createFakeClient([
			{ id: "1", status: "running", progress: 0.2 },
			{ id: "2", status: "paused", progress: 0.5 },
			{ id: "3", status: "completed", progress: 1 },
		]);

		const { result } = renderHook(() => useJobs(), { wrapper: wrapper(client) });
		await waitFor(() => expect(result.current.jobs).toHaveLength(3));

		expect(result.current.activeJobCount).toBe(2);
		expect(result.current.hasRunningJobs).toBe(true);
	});

	it("sends pause, resume and cancel mutations", async () => {
		const { client, execute } = createFakeClient([]);
		const { result } = renderHook(() => useJobs(), { wrapper: wrapper(client) });
		await waitFor(() => expect(result.current.isLoading).toBe(false));

		await act(async () => {
			await result.current.pause("job-1");
			await result.current.resume("job-1");
			await result.current.cancel("job-1");
			await new Promise<void>((resolve) => setTimeout(resolve, 0));
		});

		expect(execute).toHaveBeenCalledWith("action:jobs.pause.input", { job_id: "job-1" }, "lib-1");
		expect(execute).toHaveBeenCalledWith("action:jobs.resume.input", { job_id: "job-1" }, "lib-1");
		expect(execute).toHaveBeenCalledWith("action:jobs.cancel.input", { job_id: "job-1" }, "lib-1");
	});

	it("reports rejected controls and unsuccessful responses to the caller", async () => {
		const { client, execute } = createFakeClient();
		const onJobControlError = mock<(operation: string, error?: unknown) => void>();
		const { result } = renderHook(() => useJobs({ onJobControlError }), { wrapper: wrapper(client) });
		await waitFor(() => expect(result.current.isLoading).toBe(false));
		const error = new Error("Job is no longer running");
		execute.mockRejectedValueOnce(error).mockResolvedValueOnce({ success: false, job_id: "job-1" });

		await act(async () => {
			await result.current.pause("job-1");
			await result.current.resume("job-1");
			await result.current.cancel("job-1");
			await new Promise<void>((resolve) => setTimeout(resolve, 0));
		});

		expect(onJobControlError.mock.calls).toEqual([["pause", error], ["resume"]]);
	});

	it("updates jobs from progress and completion events", async () => {
		const onJobCompleted = mock(() => {});
		const fake = createFakeClient([
			{ id: "job-1", status: "running", progress: 0 },
		]);

		const { result } = renderHook(() => useJobs({ onJobCompleted }), {
			wrapper: wrapper(fake.client),
		});
		await waitFor(() => expect(result.current.jobs).toHaveLength(1));
		await waitFor(() => expect(fake.client.subscribeFiltered).toHaveBeenCalledTimes(1));

		act(() => {
			fake.emit({
				JobProgress: {
					job_id: "job-1",
					progress: 0.5,
					generic_progress: {
						phase: "copying",
						current_path: "/a",
						message: "Copying",
						performance: { rate: 100 },
					},
				},
			});
		});

		await waitFor(() => expect(result.current.jobs[0].progress).toBe(0.5));
		expect(result.current.jobs[0].current_phase).toBe("copying");
		expect(result.current.getSpeedHistory("job-1")).toHaveLength(1);

		fake.setJobs([{ id: "job-1", status: "completed", progress: 1 }]);
		act(() => {
			fake.emit({
				JobCompleted: { job_id: "job-1", job_type: "copy", output: { ok: true } },
			});
		});

		await waitFor(() => expect(onJobCompleted).toHaveBeenCalledWith("job-1", "copy", { ok: true }));
		expect(result.current.getSpeedHistory("job-1")).toEqual([]);
	});

	it("keeps a bounded speed history and clears it on failure and cancellation", async () => {
		const job: JobListItem = {
			id: "job-1", name: "Copy photos", device_id: "local", status: "running", progress: 0,
			action_type: null, action_context: null, created_at: "2026-12-03T00:00:00Z",
			started_at: null, completed_at: null,
		};
		const fake = createFakeClient([job, { ...job, id: "job-2" }]);
		const onJobFailed = mock(() => {});
		const onJobCancelled = mock(() => {});
		const { result, unmount } = renderHook(() => useJobs({onJobFailed, onJobCancelled}), {wrapper: wrapper(fake.client)});
		await waitFor(() => expect(result.current.jobs).toHaveLength(2));
		const progress = (jobId: string, rate: number): Event => ({
			JobProgress: {
				job_id: jobId, job_type: "copy", device_id: "local", progress: 0.5, message: null,
				generic_progress: {
					percentage: 0.5, phase: "copying", current_path: null, message: "Copying photos",
					completion: {completed: 1, total: 2, bytes_completed: null, total_bytes: null},
					performance: {rate, elapsed: null, estimated_remaining: null, error_count: 0, warning_count: 0},
				},
			},
		});
		act(() => {
			for (let sample = 1; sample <= 101; sample++) fake.emit(progress(job.id, sample));
			fake.emit(progress("job-2", 200));
		});
		const history = result.current.getSpeedHistory(job.id);
		expect(history).toHaveLength(51);
		expect(history.map(sample => sample.bytesPerSecond)).toEqual([
			...Array.from({length: 50}, (_, index) => 1.5 + index * 2), 101,
		]);
		expect(result.current.getSpeedHistory("job-2").map(sample => sample.bytesPerSecond)).toEqual([200]);

		const terminal: Event[] = [
			{JobFailed: {job_id: job.id, job_type: "copy", device_id: "local", error: "disk full"}},
			{JobCancelled: {job_id: "job-2", job_type: "copy", device_id: "local"}},
		];
		await act(async () => terminal.forEach(event => fake.emit(event)));
		expect(onJobFailed).toHaveBeenCalledWith(job.id, "copy", "disk full");
		expect(onJobCancelled).toHaveBeenCalledWith("job-2");
		expect(result.current.getSpeedHistory(job.id)).toEqual([]);
		expect(result.current.getSpeedHistory("job-2")).toEqual([]);
		unmount();
	});

	it("asks for the job events again after a refusal and catches up on what it missed", async () => {
		const fake = createFakeClient([{ id: "job-1", status: "running", progress: 0 }]);
		fake.client.subscribeFiltered.mockImplementationOnce(async () => {
			throw new Error("event bridge not ready");
		});

		const onJobCompleted = mock(() => {});
		const { result } = renderHook(() => useJobs({ onJobCompleted }), { wrapper: wrapper(fake.client) });
		await waitFor(() => expect(result.current.jobs).toHaveLength(1));
		expect(fake.client.subscribeFiltered).toHaveBeenCalledTimes(1);

		// The job finishes while there is no subscription: its event is never delivered.
		fake.setJobs([{ id: "job-1", status: "completed", progress: 1 }]);

		await waitFor(() => expect(fake.client.subscribeFiltered).toHaveBeenCalledTimes(2), { timeout: 3000 });
		await waitFor(() => expect(result.current.jobs[0].status).toBe("completed"), { timeout: 3000 });

		// Live again: the next event reaches the caller.
		act(() => {
			fake.emit({ JobCompleted: { job_id: "job-1", job_type: "copy", output: { ok: true } } });
		});
		await waitFor(() => expect(onJobCompleted).toHaveBeenCalledWith("job-1", "copy", { ok: true }));
	});

	it("reads the job list on a timer while the events stay refused, and stops on unmount", async () => {
		const fake = createFakeClient([{ id: "job-1", status: "running", progress: 0 }]);
		fake.client.subscribeFiltered.mockImplementation(async () => {
			throw new Error("event bridge not ready");
		});

		const { result, unmount } = renderHook(() => useJobs(), { wrapper: wrapper(fake.client) });
		await waitFor(() => expect(result.current.jobs).toHaveLength(1));

		fake.setJobs([{ id: "job-1", status: "paused", progress: 0.4 }]);
		await waitFor(() => expect(result.current.jobs[0].status).toBe("paused"), { timeout: 4000 });
		expect(fake.client.subscribeFiltered.mock.calls.length).toBeGreaterThan(1);

		unmount();
		const subscriptions = fake.client.subscribeFiltered.mock.calls.length;
		const requests = fake.execute.mock.calls.length;
		await new Promise((resolve) => setTimeout(resolve, 2500));
		expect(fake.client.subscribeFiltered.mock.calls.length).toBe(subscriptions);
		expect(fake.execute.mock.calls.length).toBe(requests);
	}, 10_000);
});
