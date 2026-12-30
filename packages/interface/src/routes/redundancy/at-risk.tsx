/**
 * Files of One Redundancy Status
 *
 * Enters the Explorer into "filtered" mode with a redundancy SearchFilters
 * payload, then delegates rendering to the real ExplorerView so users get
 * the full file browser experience (view modes, selection, QuickPreview,
 * context menus, drag-drop, sort, etc.).
 */

import { useEffect, useMemo, useRef } from "react";
import { useSearchParams, useNavigate } from "react-router";
import { ArrowLeft, ShieldWarning } from "@phosphor-icons/react";
import { Button, CircleButton } from "@wingdrive/primitives";
import { TopBarPortal, TopBarItem } from "../../TopBar";
import { ExplorerView, useExplorer } from "../explorer";
import { useSelection } from "../explorer/SelectionContext";
import { useTranslation } from "../../i18n";
import { protectLink, statusFilters, statusFromUrl } from "./status";

export function AtRiskFiles() {
	const { t } = useTranslation("navigation");
	const navigate = useNavigate();
	const [searchParams] = useSearchParams();
	const volumeFilter = searchParams.get("volume");
	const status = statusFromUrl(searchParams);

	const { enterFilteredMode, exitFilteredMode, sortBy, setSortBy } = useExplorer();
	const { selectedFiles } = useSelection();

	const label = t(`redundancy.files.${status}`);

	const filters = useMemo(() => statusFilters(status, volumeFilter), [status, volumeFilter]);

	// Keep filtered mode in sync with current params
	useEffect(() => {
		enterFilteredMode(filters, label);
	}, [enterFilteredMode, filters, label]);

	// Default sort to size (largest first) on mount — biggest risk/dupe first.
	// Guarded with a ref because setSortBy's identity churns whenever the
	// explorer context's derived deps update, which would otherwise loop.
	const didSetSort = useRef(false);
	useEffect(() => {
		if (didSetSort.current) return;
		didSetSort.current = true;
		// Choosing the current field again reverses it.
		if (sortBy !== "size") setSortBy("size");
	}, [sortBy, setSortBy]);

	// Exit filtered mode only when the route unmounts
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
				<ShieldWarning
					size={18}
					weight="bold"
					className="text-status-warning"
				/>
				<span className="text-sm font-semibold text-ink">{label}</span>
			</div>
		),
		[navigate, label, t],
	);

	const protectLabel =
		selectedFiles.length > 0
			? t("redundancy.protect.openSelected", { count: selectedFiles.length })
			: t("redundancy.protect.open");

	return (
		<>
			<TopBarPortal
				right={
					status === "AtRisk" ? (
						<TopBarItem
							id="redundancy-protect"
							label={protectLabel}
							priority="high"
						>
							<Button
								variant="accent"
								size="sm"
								onClick={() => {
									const link = protectLink({
										volume: volumeFilter,
										files: selectedFiles.map((file) => file.id),
									});
									navigate(link.to, { state: link.state });
								}}
							>
								{protectLabel}
							</Button>
						</TopBarItem>
					) : undefined
				}
				center={
					<TopBarItem
						id="redundancy-at-risk-title"
						label={label}
						priority="high"
					>
						{titleItem}
					</TopBarItem>
				}
			/>
			<ExplorerView />
		</>
	);
}
