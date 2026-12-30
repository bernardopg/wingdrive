import type {
	ProtectSelection,
	RedundancyStatus,
	SearchFilters,
	VolumeRedundancySummary
} from '@wingdrive/ts-client';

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

/**
 * Most selected files that fit in an address. It is saved with the tab and its history, and a
 * browser has its own limit, so a longer selection travels in the state of the navigation.
 */
export const MAX_FILES_IN_ADDRESS = 20;

/** State of a navigation with a long selection. */
export interface ProtectState {
	files: string[];
}

/**
 * Where to go to copy files to another disk, for `navigate(link.to, {state: link.state})`.
 * Without a choice the page offers every at-risk file.
 */
export function protectLink(choice: {
	volume?: string | null;
	files?: string[];
	/** An earlier run, for the files that it left at risk. */
	run?: string;
	/** Folder that is chosen when the page opens. */
	target?: string;
}): {to: string; state?: ProtectState} {
	const params = new URLSearchParams();
	const files = choice.files ?? [];
	const isLong = !choice.run && files.length > MAX_FILES_IN_ADDRESS;
	if (choice.run) params.set('run', choice.run);
	// The number says that a selection belongs to this address, also after its state is gone.
	else if (isLong) params.set('selected', String(files.length));
	else if (files.length) params.set('files', files.join(','));
	else if (choice.volume) params.set('volume', choice.volume);
	if (choice.target) params.set('to', choice.target);
	const query = params.toString();
	return {
		to: `/redundancy/protect${query && `?${query}`}`,
		...(isLong && {state: {files}})
	};
}

/**
 * The files that a `protectLink` asks for. Null when they were in the state of a navigation that is
 * over, for example after a restart. The caller must not take that for every file.
 */
export function protectSelection(params: URLSearchParams, state: unknown): ProtectSelection | null {
	const run = params.get('run');
	if (run) return {Run: run};
	if (params.has('selected')) {
		const files = (state as Partial<ProtectState> | null)?.files;
		return files?.length ? {Files: files} : null;
	}
	const files = params.get('files')?.split(',').filter(Boolean);
	if (files?.length) return {Files: files};
	const volume = params.get('volume');
	return volume ? {Volume: volume} : 'AtRisk';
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
