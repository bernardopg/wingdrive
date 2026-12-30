import type { ExtendedJobListItem, ProtectRun } from "@wingdrive/ts-client";
import { Button, ProgressBar } from "@wingdrive/primitives";
import { useTranslation } from "../../../i18n";
import { formatBytes } from "../status";

interface ProtectRunCardProps {
	run: ProtectRun;
	/** The job of the run with its live progress, while the job list has it. */
	job?: ExtendedJobListItem;
	onPause: () => void;
	onResume: () => void;
	onCancel: () => void;
	onRetry: () => void;
}

/** Whether the job of a run can still make copies. */
export function isActive(run: ProtectRun): boolean {
	return ["queued", "running", "paused"].includes(run.job_status ?? "");
}

/** One run: how far it got, its controls, and the files that it left at risk with the reason. */
export function ProtectRunCard({
	run,
	job,
	onPause,
	onResume,
	onCancel,
	onRetry,
}: ProtectRunCardProps) {
	const { t, i18n } = useTranslation("navigation");
	const active = isActive(run);
	const count = (key: string, files: number) =>
		t(`redundancy.protect.run.${key}`, {
			count: files,
			formattedCount: files.toLocaleString(),
		});
	const done = run.total_bytes > 0 ? run.protected_bytes / run.total_bytes : 0;
	const progress = Math.round((job?.generic_progress?.percentage ?? done) * 100);
	const unprotected = run.failed_count + run.waiting_count;

	return (
		<li className="space-y-2 rounded-lg border border-app-line bg-app-box/50 p-3 text-xs text-ink-dull">
			<div className="flex flex-wrap items-center gap-2">
				<div className="min-w-0 flex-1">
					<div className="text-sm font-medium text-ink">
						{t("redundancy.protect.run.progress", {
							done: run.protected_count.toLocaleString(),
							count: run.file_count,
							total: run.file_count.toLocaleString(),
							size: formatBytes(run.protected_bytes),
						})}
					</div>
					<div className="truncate" title={run.target}>
						{t("redundancy.protect.run.target", {
							target: run.target,
							date: new Date(run.created_at).toLocaleString(i18n.language),
						})}
					</div>
				</div>
				<span className="text-ink">
					{t(`redundancy.protect.run.status.${run.job_status ?? "unknown"}`)}
				</span>
				{(run.job_status === "running" || run.job_status === "queued") && (
					<Button size="sm" variant="gray" onClick={onPause}>
						{t("redundancy.protect.run.pause")}
					</Button>
				)}
				{run.job_status === "paused" && (
					<Button size="sm" variant="accent" onClick={onResume}>
						{t("redundancy.protect.run.resume")}
					</Button>
				)}
				{active && (
					<Button size="sm" variant="gray" onClick={onCancel}>
						{t("redundancy.protect.run.cancel")}
					</Button>
				)}
				{!active && unprotected > 0 && (
					<Button size="sm" variant="accent" onClick={onRetry}>
						{t("redundancy.protect.run.retry")}
					</Button>
				)}
			</div>
			{active && (
				<div role="group" aria-label={t("redundancy.protect.run.progressLabel")}>
					<ProgressBar percent={progress} />
				</div>
			)}
			{!active && run.waiting_count > 0 && <p>{count("waiting", run.waiting_count)}</p>}
			{run.retried_count > 0 && <p>{count("retried", run.retried_count)}</p>}
			{run.failed_count > 0 && (
				<div>
					<p className="text-status-warning">{count("failed", run.failed_count)}</p>
					<ul className="mt-1 max-h-48 space-y-1 overflow-auto">
						{run.failures.map((failure) => (
							<li key={failure.file_id} title={failure.detail ?? undefined}>
								<span className="block truncate text-ink" title={failure.path}>
									{failure.path}
								</span>
								{t(`redundancy.protect.problem.${failure.problem}`)}
							</li>
						))}
						{run.failed_count > run.failures.length && (
							<li>{count("more", run.failed_count - run.failures.length)}</li>
						)}
					</ul>
				</div>
			)}
		</li>
	);
}
