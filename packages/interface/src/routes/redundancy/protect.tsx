/**
 * Second Copies
 *
 * Copies files that only one disk holds to another one. A folder is chosen
 * first, then the preview says what will happen, and only then a run can start.
 * The runs below keep the files that are still at risk, with a retry.
 */

import { useEffect, useMemo, useRef, useState } from "react";
import { useLocation, useNavigate, useSearchParams } from "react-router";
import { ArrowLeft, ShieldPlus } from "@phosphor-icons/react";
import { Button, CircleButton } from "@wingdrive/primitives";
import { useQueryClient } from "@tanstack/react-query";
import { TopBarPortal, TopBarItem } from "../../TopBar";
import { useJobsContext } from "../../components/JobManager/hooks/JobsContext";
import { useLibraryMutation, useLibraryQuery } from "../../contexts/WingDriveContext";
import { useTranslation } from "../../i18n";
import { ProtectPreview } from "./components/ProtectPreview";
import { isActive, ProtectRunCard } from "./components/ProtectRunCard";
import { ProtectTargets } from "./components/ProtectTargets";
import { protectLink, protectSelection, statusUrl } from "./status";

/** How often a run that is not over is read again. */
const POLL_MS = 1000;

export function ProtectFiles() {
	const { t } = useTranslation("navigation");
	const navigate = useNavigate();
	const queries = useQueryClient();
	const jobs = useJobsContext();
	const [searchParams] = useSearchParams();
	const { state } = useLocation();
	const selection = useMemo(
		() => protectSelection(searchParams, state),
		[searchParams, state],
	);

	const address = searchParams.toString();
	const [choice, setChoice] = useState({ address, target: searchParams.get("to") });
	// Another address is another selection, and the folder that goes with it.
	const target = choice.address === address ? choice.target : searchParams.get("to");

	const { data: targets, error: targetsError } = useLibraryQuery(
		{ type: "redundancy.protect_targets", input: { selection: selection ?? "AtRisk" } },
		{ enabled: !!selection },
	);
	const {
		data: preview,
		error: previewError,
		isFetching,
	} = useLibraryQuery(
		{
			type: "redundancy.protect_preview",
			input: { selection: selection ?? "AtRisk", target: target ?? "", limit: 100 },
		},
		// An old preview would be refused by the core.
		{ enabled: !!selection && !!target, staleTime: 0, gcTime: 0 },
	);
	const { data: history, error: historyError } = useLibraryQuery(
		{ type: "redundancy.protect_runs", input: { limit: 5 } },
		{
			refetchInterval: (query) => (query.state.data?.runs.some(isActive) ? POLL_MS : false),
		},
	);
	const protect = useLibraryMutation("redundancy.protect");

	const refresh = (...types: string[]) => {
		for (const type of types) void queries.invalidateQueries({ queryKey: [type] });
	};

	// The end of a run changes every number that this page and the dashboard show.
	const activeRuns = history?.runs.filter(isActive).length ?? 0;
	const lastActive = useRef(activeRuns);
	useEffect(() => {
		if (activeRuns < lastActive.current) {
			for (const type of [
				"redundancy.summary",
				"redundancy.protect_targets",
				"redundancy.protect_preview",
			]) {
				void queries.invalidateQueries({ queryKey: [type] });
			}
		}
		lastActive.current = activeRuns;
	}, [activeRuns, queries]);

	const start = async () => {
		if (!selection || !target || !preview) return;
		try {
			await protect.mutateAsync({ selection, target, plan: preview.plan });
			// The preview was about these files, and the run below has them now.
			setChoice({ address, target: null });
		} catch {
			// The page shows the reason. A new preview has the plan that can start.
		}
		refresh("redundancy.protect_runs", "redundancy.protect_preview");
	};

	const loadError = targetsError ?? previewError ?? historyError;
	const lostFiles = Number(searchParams.get("selected")) || 0;
	const isUsable = targets?.targets.some((item) => !item.problem);

	const titleItem = useMemo(
		() => (
			<div className="flex items-center gap-2">
				<CircleButton
					icon={ArrowLeft}
					title={t("redundancy.back")}
					onClick={() => navigate("/redundancy")}
				/>
				<ShieldPlus size={18} weight="bold" className="text-ink" />
				<h1 className="text-sm font-semibold text-ink">{t("redundancy.protect.title")}</h1>
			</div>
		),
		[navigate, t],
	);

	return (
		<>
			<TopBarPortal
				left={
					<TopBarItem
						id="redundancy-protect-title"
						label={t("redundancy.protect.title")}
						priority="high"
					>
						{titleItem}
					</TopBarItem>
				}
			/>
			<div className="h-full space-y-6 overflow-auto p-4">
				<p className="max-w-3xl text-sm text-ink-dull">{t("redundancy.protect.intro")}</p>

				{(protect.error || loadError) && (
					<p
						role="alert"
						className="rounded-lg border border-status-error/30 bg-status-error/5 p-3 text-sm text-ink"
					>
						{protect.error
							? t("redundancy.protect.failed", { error: protect.error.message })
							: t("redundancy.loadFailed", { error: loadError?.message })}
					</p>
				)}

				{!selection && (
					<div className="space-y-3 rounded-lg border border-app-line bg-app-box/50 p-3 text-sm text-ink">
						<p>
							{t("redundancy.protect.selectionLost", {
								count: lostFiles,
								formattedCount: lostFiles.toLocaleString(),
							})}
						</p>
						<Button
							variant="accent"
							size="sm"
							onClick={() => navigate(statusUrl("AtRisk"))}
						>
							{t("redundancy.viewAtRisk")}
						</Button>
					</div>
				)}
				{targets && (
					<ProtectTargets
						targets={targets.targets}
						chosen={target}
						onChoose={(path) => {
							protect.reset();
							setChoice({ address, target: path });
						}}
					/>
				)}
				{targets && !isUsable && (
					<p className="text-sm text-ink-dull">{t("redundancy.protect.target.none")}</p>
				)}

				{target && preview && <ProtectPreview preview={preview} />}
				{selection && target && (
					<Button
						variant="accent"
						disabled={!preview?.can_start || isFetching || protect.isPending}
						onClick={() => void start()}
					>
						{t("redundancy.protect.start", {
							count: preview?.file_count ?? 0,
							formattedCount: (preview?.file_count ?? 0).toLocaleString(),
						})}
					</Button>
				)}

				{!!history?.runs.length && (
					<section aria-labelledby="protect-runs">
						<h2 id="protect-runs" className="mb-2 text-sm font-medium text-ink">
							{t("redundancy.protect.run.title")}
						</h2>
						<ul className="space-y-2">
							{history.runs.map((run) => {
								const control = (action: (job: string) => Promise<void>) => () => {
									if (run.job_id) {
										void action(run.job_id).finally(() =>
											refresh("redundancy.protect_runs"),
										);
									}
								};
								return (
									<ProtectRunCard
										key={run.run_id}
										run={run}
										job={jobs.jobs.find((job) => job.id === run.job_id)}
										onPause={control(jobs.pause)}
										onResume={control(jobs.resume)}
										onCancel={control(jobs.cancel)}
										onRetry={() =>
											navigate(protectLink({ run: run.run_id, target: run.target }).to)
										}
									/>
								);
							})}
						</ul>
					</section>
				)}
			</div>
		</>
	);
}
