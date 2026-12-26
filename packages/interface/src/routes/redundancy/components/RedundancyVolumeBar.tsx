import type {VolumeRedundancySummary} from "@wingdrive/ts-client";
import { motion } from "framer-motion";
import { useNavigate } from "react-router";
import { useTranslation } from "../../../i18n";
import { formatBytes, STATUSES, statusUrl } from "../status";

interface RedundancyVolumeBarProps {
	volume: VolumeRedundancySummary;
	/** Names of the other volumes on the same physical disk. */
	sameDisk: string[];
}

export function RedundancyVolumeBar({ volume, sameDisk }: RedundancyVolumeBarProps) {
	const { t, i18n } = useTranslation("navigation");
	const navigate = useNavigate();
	const segments = STATUSES.map(({ status, color, bytes, files }) => ({
		status,
		color,
		bytes: volume[bytes],
		files: volume[files],
	})).filter(({ files }) => files > 0);
	const name = volume.display_name || t("items.unknownVolume");
	const segmentTitle = (segment: (typeof segments)[number]) =>
		t(`redundancy.segment.${segment.status}`, {
			size: formatBytes(segment.bytes),
			count: segment.files,
			formattedCount: segment.files.toLocaleString(),
		});

	return (
		<div className="rounded-lg border border-app-line bg-app-box/50 p-3">
			{/* Header */}
			<div className="mb-2 flex items-center justify-between gap-3">
				<span className="truncate text-sm font-medium text-ink">
					{name}
				</span>
				<span className="shrink-0 text-xs text-ink-dull">
					{t("redundancy.fileCount", {count: volume.total_file_count, formattedCount: volume.total_file_count.toLocaleString()})}
				</span>
			</div>

			{/* Bar: the legend below has the same links for the keyboard. */}
			<div className="flex h-3 w-full overflow-hidden rounded-full bg-app-box" aria-hidden>
				{segments.filter(({ bytes }) => bytes > 0).map((segment, index) => (
					<motion.div
						key={segment.status}
						className={`h-full cursor-pointer hover:brightness-110 ${segment.color}`}
						initial={{ width: 0 }}
						animate={{ width: `${(segment.bytes / volume.total_bytes) * 100}%` }}
						transition={{
							duration: 0.6,
							ease: [0.25, 1, 0.5, 1],
							delay: index * 0.1,
						}}
						title={segmentTitle(segment)}
						onClick={() => navigate(statusUrl(segment.status, volume.volume_uuid))}
					/>
				))}
			</div>

			{/* Legend */}
			<div className="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-xs text-ink-dull">
				{segments.map((segment) => (
					<button
						key={segment.status}
						type="button"
						className="flex items-center gap-1.5 rounded-md hover:text-ink"
						title={segmentTitle(segment)}
						onClick={() => navigate(statusUrl(segment.status, volume.volume_uuid))}
					>
						<span className={`size-2 rounded-full ${segment.color}`} aria-hidden />
						{t(`redundancy.legend.${segment.status}`, { size: formatBytes(segment.bytes) })}
					</button>
				))}
			</div>

			{/* What the library knows about the disk behind the volume */}
			<div className="mt-1 flex flex-wrap gap-x-4 text-xs text-ink-dull">
				{!volume.is_online && (
					<span>
						{t("redundancy.lastSeen", {
							date: new Date(volume.last_seen_at).toLocaleDateString(i18n.language),
						})}
					</span>
				)}
				{sameDisk.length > 0 && (
					<span>{t("redundancy.sameDisk", { names: sameDisk.join(", ") })}</span>
				)}
				{!volume.physical_disk && <span>{t("redundancy.diskUnknown")}</span>}
			</div>
		</div>
	);
}
