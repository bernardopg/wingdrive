import type {
	ExplorerSearchDefinition,
	Location,
	SearchWorkspace,
	WingPath
} from '@wingdrive/ts-client';
import type {SearchFilters, SortBy} from '../context';
import {SEARCH_DATE_PRESETS, SEARCH_SIZE_PRESETS} from './searchQuery';

export function remember(state: SearchWorkspace, query: string) {
	const text = query.trim();
	if (!state.history_limit || text.length < 2) return state;
	return {
		...state,
		recent: [text, ...state.recent.filter((item) => item !== text)].slice(
			0,
			state.history_limit
		)
	};
}

export function addMembers(existing: string[], selection: string[]) {
	return Array.from(new Set([...existing, ...selection]));
}

export function sameRoot(left: WingPath, right: WingPath) {
	return (
		'Physical' in left &&
		'Physical' in right &&
		left.Physical.device_slug === right.Physical.device_slug &&
		left.Physical.path === right.Physical.path
	);
}

export function restoreSettings(
	item: ExplorerSearchDefinition,
	locations: Location[]
) {
	const sortBy = (
		[
			'name',
			'size',
			'modified',
			'type',
			'created',
			'datetaken'
		] satisfies SortBy[]
	).find((key) => key === item.sort_by);
	const size = SEARCH_SIZE_PRESETS.find(
		(p) => p.preset === item.size_preset
	)?.preset;
	const modified = SEARCH_DATE_PRESETS.find(
		(p) => p.preset === item.date_preset
	)?.preset;
	const since = item.filters.date_range?.start;
	if (
		!sortBy ||
		(item.size_preset && !size) ||
		(item.date_preset && (!modified || !since))
	)
		return null;
	const root = item.root;
	if (!root && (item.location_id || item.folder)) return null;
	if (root && (!('Physical' in root) || !item.location_id)) return null;
	if (root) {
		const location = locations.find(
			(l) => l.id === item.location_id && l.is_available
		);
		if (!location || !('Physical' in location.wing_path)) return null;
		if (!item.folder && !sameRoot(location.wing_path, root)) return null;
	}
	const filters: SearchFilters = {
		size,
		modified: modified && since ? {preset: modified, since} : undefined,
		fileTypes: item.filters.file_types ?? undefined,
		contentTypes: item.filters.content_types ?? undefined,
		includeHidden: item.filters.include_hidden ?? undefined,
		semantic: item.semantic,
		byTopic: item.by_topic
	};
	return {filters, sortBy};
}
