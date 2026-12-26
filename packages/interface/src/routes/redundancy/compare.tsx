/**
 * Volume Comparison View
 *
 * Pick two volumes and see which files are unique to each or shared.
 * Once both volumes are selected, switches the Explorer into filtered mode
 * with the appropriate SearchFilters — the real ExplorerView renders the
 * results so users keep selection, QuickPreview, context menus, drag-drop, etc.
 */

import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router";
import { ArrowLeft, ArrowsLeftRight, ShieldCheck } from "@phosphor-icons/react";
import { CircleButton } from "@wingdrive/primitives";
import { TopBarPortal, TopBarItem } from "../../TopBar";
import { useLibraryQuery } from "../../contexts/WingDriveContext";
import { ExplorerView, useExplorer } from "../explorer";
import { useTranslation } from "../../i18n";
import { compareFilters, formatBytes, volumesOnSameDisk, type CompareMode } from "./status";

export function CompareVolumes() {
	const { t } = useTranslation("navigation");
	const navigate = useNavigate();
	const [volumeA, setVolumeA] = useState<string | null>(null);
	const [volumeB, setVolumeB] = useState<string | null>(null);
	const [mode, setMode] = useState<CompareMode>("unique_a");

	const { enterFilteredMode, exitFilteredMode, sortBy, setSortBy } = useExplorer();

	const { data: summaryData } = useLibraryQuery({
		type: "redundancy.summary",
		input: {},
	});

	const volumes = summaryData?.volumes ?? [];

	const volumeAName =
		volumes.find((v) => v.volume_uuid === volumeA)?.display_name ??
		t("redundancy.volumeA");
	const volumeBName =
		volumes.find((v) => v.volume_uuid === volumeB)?.display_name ??
		t("redundancy.volumeB");

	const hasBoth = !!volumeA && !!volumeB && volumeA !== volumeB;

	const filters = useMemo(
		() => (volumeA && volumeB && volumeA !== volumeB ? compareFilters(mode, volumeA, volumeB) : null),
		[mode, volumeA, volumeB],
	);

	const compared = volumes.filter((v) => v.volume_uuid === volumeA || v.volume_uuid === volumeB);
	const withoutDisk = compared.find((v) => !v.physical_disk);
	const unhashed = compared.reduce((sum, v) => sum + v.unhashed_file_count, 0);

	const label = useMemo(() => {
		if (!hasBoth) return t("redundancy.compareVolumes");
		switch (mode) {
			case "unique_a":
				return t("redundancy.uniqueTo", {name: volumeAName});
			case "unique_b":
				return t("redundancy.uniqueTo", {name: volumeBName});
			case "shared":
				return t("redundancy.sharedBetween", {first: volumeAName, second: volumeBName});
		}
	}, [hasBoth, mode, volumeAName, volumeBName, t]);

	// Sync filtered mode whenever selection changes (only when both selected)
	useEffect(() => {
		if (filters) {
			enterFilteredMode(filters, label);
		} else {
			// Ensure we're not stuck in an old filtered state if user clears a picker
			exitFilteredMode();
		}
	}, [enterFilteredMode, exitFilteredMode, filters, label]);

	// Default sort to size (largest first) on mount. Guarded with a ref
	// because setSortBy's identity churns when context deps update.
	const didSetSort = useRef(false);
	useEffect(() => {
		if (didSetSort.current) return;
		didSetSort.current = true;
		// Choosing the current field again reverses it.
		if (sortBy !== "size") setSortBy("size");
	}, [sortBy, setSortBy]);

	// Exit filtered mode when leaving the route
	useEffect(() => {
		return () => exitFilteredMode();
	}, [exitFilteredMode]);

	const titleItem = useMemo(
		() => (
			<div className="flex items-center gap-2">
				<CircleButton
					icon={ArrowLeft}
					title={t("redundancy.back")}
					onClick={() => navigate("/redundancy")}
				/>
				<ArrowsLeftRight size={18} weight="bold" className="text-ink" />
				<span className="text-sm font-semibold text-ink">{label}</span>
			</div>
		),
		[navigate, label, t],
	);

	return (
		<>
			<TopBarPortal
				center={
					<TopBarItem
						id="redundancy-compare-title"
						label={t("redundancy.compareVolumes")}
						priority="high"
					>
						{titleItem}
					</TopBarItem>
				}
			/>

			<div className="flex h-full flex-col overflow-hidden">
				{/* Picker + mode toggle */}
				<div className="border-b border-app-line bg-app-box/30 p-3 space-y-2">
					<div className="flex items-center gap-2">
						<select
							value={volumeA ?? ""}
							onChange={(e) => setVolumeA(e.target.value || null)}
							className="flex-1 rounded-lg border border-app-line bg-app-box/50 px-3 py-1.5 text-sm text-ink"
						>
							<option value="">{t("redundancy.selectVolumeA")}</option>
							{volumes.map((v) => (
								<option
									key={v.volume_uuid}
									value={v.volume_uuid}
									disabled={v.volume_uuid === volumeB}
								>
									{v.display_name ?? v.volume_uuid} (
									{formatBytes(v.total_bytes)})
								</option>
							))}
						</select>
						<ArrowsLeftRight
							size={16}
							className="flex-shrink-0 text-symbol"
						/>
						<select
							value={volumeB ?? ""}
							onChange={(e) => setVolumeB(e.target.value || null)}
							className="flex-1 rounded-lg border border-app-line bg-app-box/50 px-3 py-1.5 text-sm text-ink"
						>
							<option value="">{t("redundancy.selectVolumeB")}</option>
							{volumes.map((v) => (
								<option
									key={v.volume_uuid}
									value={v.volume_uuid}
									disabled={v.volume_uuid === volumeA}
								>
									{v.display_name ?? v.volume_uuid} (
									{formatBytes(v.total_bytes)})
								</option>
							))}
						</select>
					</div>

					{hasBoth && (
						<div className="flex gap-1 rounded-lg border border-app-line bg-app-box/50 p-1">
							<ModeButton
								active={mode === "unique_a"}
								onClick={() => setMode("unique_a")}
								label={t("redundancy.uniqueTo", {name: volumeAName})}
							/>
							<ModeButton
								active={mode === "shared"}
								onClick={() => setMode("shared")}
								label={t("redundancy.shared")}
							/>
							<ModeButton
								active={mode === "unique_b"}
								onClick={() => setMode("unique_b")}
								label={t("redundancy.uniqueTo", {name: volumeBName})}
							/>
						</div>
					)}
					{hasBoth && compared.length === 2 && (
						<div className="space-y-1 text-xs text-ink-dull" role="note">
							{volumesOnSameDisk(compared[0]!, compared).length > 0 && (
								<p>{t("redundancy.compareSameDisk")}</p>
							)}
							{withoutDisk && (
								<p>
									{t("redundancy.compareDiskUnknown", {
										name: withoutDisk.display_name || t("items.unknownVolume"),
									})}
								</p>
							)}
							{unhashed > 0 && (
								<p>
									{t("redundancy.compareUnhashed", {
										count: unhashed,
										formattedCount: unhashed.toLocaleString(),
									})}
								</p>
							)}
						</div>
					)}
				</div>

				{/* Results */}
				<div className="flex-1 overflow-hidden">
					{!hasBoth ? (
						<div className="flex flex-col items-center justify-center gap-2 py-16 text-ink-dull">
							<ShieldCheck size={48} weight="thin" className="text-symbol" />
							<span className="text-sm">
								{t("redundancy.selectTwoVolumes")}
							</span>
						</div>
					) : (
						<ExplorerView />
					)}
				</div>
			</div>
		</>
	);
}

function ModeButton({
	active,
	onClick,
	label,
}: {
	active: boolean;
	onClick: () => void;
	label: string;
}) {
	return (
		<button
			onClick={onClick}
			className={`flex-1 rounded-md px-3 py-1.5 text-xs font-medium transition-colors ${
				active ? "bg-accent text-accent-ink" : "text-ink-dull hover:text-ink"
			}`}
		>
			{label}
		</button>
	);
}
