import type {RedundancyStatus, SearchFilters, VolumeRedundancySummary} from '@wingdrive/ts-client';

type SummaryField = keyof VolumeRedundancySummary;

/** How each status looks and where the summary keeps its numbers, in the order of the bars. */
export const STATUSES = [
	{status: 'Redundant', color: 'bg-status-success/70', bytes: 'redundant_bytes', files: 'redundant_file_count'},
	{status: 'OfflineCopy', color: 'bg-status-info/70', bytes: 'offline_copy_bytes', files: 'offline_copy_file_count'},
	{status: 'UnknownDisk', color: 'bg-ink-dull/80', bytes: 'unknown_disk_bytes', files: 'unknown_disk_file_count'},
	{status: 'AtRisk', color: 'bg-status-warning/70', bytes: 'at_risk_bytes', files: 'at_risk_file_count'},
	{status: 'Unhashed', color: 'bg-ink-faint/60', bytes: 'unhashed_bytes', files: 'unhashed_file_count'}
] as const satisfies readonly {status: RedundancyStatus; color: string; bytes: SummaryField; files: SummaryField}[];

/** Address of the list of files that a number of the summary counts. */
export function statusUrl(status: RedundancyStatus, volume?: string): string {
	const params = new URLSearchParams({status});
	if (volume) params.set('volume', volume);
	return `/redundancy/at-risk?${params}`;
}

/** The status an address asks for. Tabs saved before the statuses only say `at_risk=false`. */
export function statusFromUrl(params: URLSearchParams): RedundancyStatus {
	const wanted = params.get('status');
	return (
		STATUSES.find(({status}) => status === wanted)?.status ??
		(params.get('at_risk') === 'false' ? 'Redundant' : 'AtRisk')
	);
}

/** Files with a status, on one volume or in the whole library. */
export function statusFilters(status: RedundancyStatus, volume: string | null): SearchFilters {
	return {redundancy: [status], volumes: volume ? [volume] : null};
}

export type CompareMode = 'unique_a' | 'shared' | 'unique_b';

/**
 * Files of the comparison that are stored on the volumes it names. `on_volumes` and
 * `not_on_volumes` alone follow the content, so they also return its copies on a third volume.
 */
export function compareFilters(mode: CompareMode, a: string, b: string): SearchFilters {
	switch (mode) {
		case 'unique_a':
			return {volumes: [a], not_on_volumes: [b]};
		case 'unique_b':
			return {volumes: [b], not_on_volumes: [a]};
		case 'shared':
			return {volumes: [a, b], on_volumes: [a, b]};
	}
}

/** Other volumes on the disk of this one. Empty when the disk is unknown. */
export function volumesOnSameDisk(
	volume: VolumeRedundancySummary,
	volumes: VolumeRedundancySummary[]
): VolumeRedundancySummary[] {
	if (!volume.physical_disk) return [];
	return volumes.filter(
		(other) =>
			other.volume_uuid !== volume.volume_uuid && other.physical_disk === volume.physical_disk
	);
}

export function formatBytes(bytes: number): string {
	if (bytes === 0) return '0 B';
	const k = 1024;
	const sizes = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];
	const i = Math.floor(Math.log(bytes) / Math.log(k));
	return `${(bytes / Math.pow(k, i)).toFixed(1)} ${sizes[i]}`;
}
