/**
 * Redundancy Dashboard
 *
 * Shows library-wide replication score, per-volume redundancy bars,
 * and an at-risk data callout. Every number opens the files that it counts.
 */

import { useMemo } from "react";
import { useNavigate } from "react-router";
import { ShieldCheck, Warning, ArrowRight } from "@phosphor-icons/react";
import { motion } from "framer-motion";
import { TopBarPortal, TopBarItem } from "../../TopBar";
import { useLibraryQuery } from "../../contexts/WingDriveContext";
import { RedundancyVolumeBar } from "./components/RedundancyVolumeBar";
import { useTranslation } from "../../i18n";
import { formatBytes, protectLink, STATUSES, statusUrl, volumesOnSameDisk } from "./status";

export function RedundancyDashboard() {
	const { t } = useTranslation("navigation");
	const navigate = useNavigate();

	const { data, error } = useLibraryQuery({
		type: "redundancy.summary",
		input: {},
	});

	const scorePercent = useMemo(() => {
		if (!data) return 0;
		const score = data.library_totals.replication_score ?? 0;
		// 99.9% must not read as if every file were safe.
		return score < 1 ? Math.min(99, Math.round(score * 100)) : 100;
	}, [data]);

	const scoreColor =
		scorePercent >= 75
			? "text-status-success"
			: scorePercent >= 40
				? "text-status-warning"
				: "text-status-error";

	const topBarTitle = useMemo(
		() => (
			<div className="flex items-center gap-2">
				<ShieldCheck size={20} weight="bold" className="text-ink" />
				<h1 className="text-xl font-bold text-ink">{t("redundancy.title")}</h1>
			</div>
		),
		[t],
	);

	if (!data) {
		return (
			<>
				<TopBarPortal
					left={
						<TopBarItem
							id="redundancy-title"
							label={t("redundancy.title")}
							priority="high"
						>
							{topBarTitle}
						</TopBarItem>
					}
				/>
				<div
					className="flex h-full items-center justify-center text-ink-dull"
					role={error ? "alert" : "status"}
				>
					{error
						? t("redundancy.loadFailed", { error: error.message })
						: t("redundancy.loading")}
				</div>
			</>
		);
	}

	const { library_totals, volumes } = data;
	const totalAtRiskFiles = library_totals.at_risk_file_count;

	return (
		<>
			<TopBarPortal
				left={
					<TopBarItem
						id="redundancy-title"
						label={t("redundancy.title")}
						priority="high"
					>
						{topBarTitle}
					</TopBarItem>
				}
			/>

			<div className="flex h-full flex-col overflow-hidden">
				<div className="flex-1 overflow-auto p-4 space-y-4">
				{/* Replication Score + At-Risk Summary */}
					<div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
						{/* Replication Score Card */}
						<div className="flex items-center gap-4 rounded-lg border border-app-line bg-app-box/50 p-4">
							<div className="flex flex-col items-center">
								<motion.span
									className={`text-4xl font-bold ${scoreColor}`}
									initial={{ opacity: 0, scale: 0.5 }}
									animate={{ opacity: 1, scale: 1 }}
									transition={{ duration: 0.4 }}
								>
									{scorePercent}%
								</motion.span>
								<span className="text-xs text-ink-dull">
									{t("redundancy.score")}
								</span>
							</div>
							<div className="flex-1 space-y-1 text-xs text-ink-dull">
								{STATUSES.map(({ status, bytes, files }) =>
									// The two that every library has stay visible at zero.
									library_totals[files] > 0 || status === "Redundant" || status === "AtRisk" ? (
										<button
											key={status}
											type="button"
											className="block rounded-md text-left hover:text-ink"
											onClick={() => navigate(statusUrl(status))}
										>
											<span className="text-ink">
												{formatBytes(library_totals[`total_${bytes}`])}
											</span>{" "}
											{t(`redundancy.total.${status}`)}
										</button>
									) : null,
								)}
								<div>
									<span className="text-ink">
										{formatBytes(
											library_totals.total_unique_content_bytes,
										)}
									</span>{" "}
									{t("redundancy.uniqueContentTotal")}
								</div>
							</div>
						</div>

						{/* At-Risk Callout */}
						<button
							onClick={() => navigate(statusUrl("AtRisk"))}
							className="flex items-center gap-4 rounded-lg border border-status-warning/30 bg-status-warning/5 p-4 text-left transition-colors hover:bg-status-warning/10"
						>
							<Warning
								size={32}
								weight="fill"
								className="flex-shrink-0 text-status-warning"
							/>
							<div className="flex-1">
								<div className="text-sm font-medium text-ink">
									{t("redundancy.atRiskFileCount", {count: totalAtRiskFiles, formattedCount: totalAtRiskFiles.toLocaleString()})}
								</div>
								<div className="text-xs text-ink-dull">
									{formatBytes(
										library_totals.total_at_risk_bytes,
									)}{" "}
									{t("redundancy.dataOnOneDisk")}
								</div>
							</div>
							<ArrowRight
								size={16}
								className="flex-shrink-0 text-symbol"
							/>
						</button>
					</div>

					{/* Per-Volume Redundancy Bars */}
					<div>
						<h2 className="mb-2 text-sm font-medium text-ink-dull">
							{t("redundancy.volumeBreakdown")}
						</h2>
						<div className="space-y-2">
							{volumes.length === 0 ? (
								<div className="rounded-lg border border-app-line bg-app-box/50 p-6 text-center text-sm text-ink-dull">
									{t("redundancy.noIndexedVolumes")}
								</div>
							) : (
								volumes.map((vol) => (
									<RedundancyVolumeBar
										key={vol.volume_uuid}
										volume={vol}
										sameDisk={volumesOnSameDisk(vol, volumes).map(
											(other) => other.display_name || t("items.unknownVolume"),
										)}
									/>
								))
							)}
						</div>
						{library_totals.files_without_volume > 0 && (
							<p className="mt-2 text-xs text-ink-dull">
								{t("redundancy.filesWithoutVolume", {
									count: library_totals.files_without_volume,
									formattedCount: library_totals.files_without_volume.toLocaleString(),
								})}
							</p>
						)}
					</div>

					{/* Quick Actions */}
					<div className="flex flex-wrap gap-2">
						<button
							onClick={() => navigate(protectLink({}).to)}
							className="rounded-lg border border-accent bg-accent px-4 py-2 text-sm text-accent-ink hover:brightness-110"
						>
							{t("redundancy.protect.open")}
						</button>
						<button
							onClick={() => navigate("/redundancy/compare")}
							className="rounded-lg border border-app-line bg-app-box/50 px-4 py-2 text-sm text-ink transition-colors hover:bg-app-hover"
						>
							{t("redundancy.compareVolumes")}
						</button>
						<button
							onClick={() => navigate(statusUrl("AtRisk"))}
							className="rounded-lg border border-app-line bg-app-box/50 px-4 py-2 text-sm text-ink transition-colors hover:bg-app-hover"
						>
							{t("redundancy.viewAtRisk")}
						</button>
					</div>
				</div>
			</div>
		</>
	);
}
