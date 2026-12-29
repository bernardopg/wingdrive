import type {
	ContentKind,
	FileSearchInput,
	Location,
	SortDirection,
	SortField,
	WingPath
} from '@wingdrive/ts-client';
import type {
	SearchDatePreset,
	SearchFilters,
	SearchScope,
	SearchSizePreset,
	SortBy
} from '../context';

/** Results per search page. One extra row is requested to detect a next page. */
export const SEARCH_PAGE_SIZE = 200;

/** Delay before a typed query runs, so each keystroke does not start a search. */
export const SEARCH_DEBOUNCE_MS = 300;

export const MIN_SEARCH_LENGTH = 2;

/** Content kinds offered as search filters, in display order. */
export const SEARCH_CONTENT_KINDS: {kind: ContentKind; label: string}[] = [
	{kind: 'image', label: 'search.images'},
	{kind: 'video', label: 'search.videos'},
	{kind: 'audio', label: 'search.audio'},
	{kind: 'document', label: 'search.documents'},
	{kind: 'text', label: 'search.text'},
	{kind: 'code', label: 'search.code'},
	{kind: 'archive', label: 'search.archives'}
];

/** Size pills. Each matches one daemon size facet bucket, so the facet is the pill's count. */
export const SEARCH_SIZE_PRESETS: {
	preset: SearchSizePreset;
	label: string;
	facet: string;
	min: number | null;
	max: number | null;
}[] = [
	{
		preset: 'tiny',
		label: 'search.sizeTiny',
		facet: '< 1 KB',
		min: null,
		max: 1023
	},
	{
		preset: 'small',
		label: 'search.sizeSmall',
		facet: '1 KB - 1 MB',
		min: 1024,
		max: 1024 ** 2 - 1
	},
	{
		preset: 'medium',
		label: 'search.sizeMedium',
		facet: '1 MB - 1 GB',
		min: 1024 ** 2,
		max: 1024 ** 3 - 1
	},
	{
		preset: 'huge',
		label: 'search.sizeHuge',
		facet: '> 1 GB',
		min: 1024 ** 3,
		max: null
	}
];

/** Modified-date pills. Date facets are exclusive buckets, so a pill counts its bucket and every newer one. */
export const SEARCH_DATE_PRESETS: {
	preset: SearchDatePreset;
	label: string;
	days: number;
	facets: string[];
}[] = [
	{preset: 'day', label: 'search.pastDay', days: 1, facets: ['Today']},
	{
		preset: 'week',
		label: 'search.pastWeek',
		days: 7,
		facets: ['Today', 'This week']
	},
	{
		preset: 'month',
		label: 'search.pastMonth',
		days: 30,
		facets: ['Today', 'This week', 'This month']
	},
	{
		preset: 'year',
		label: 'search.pastYear',
		days: 365,
		facets: ['Today', 'This week', 'This month', 'This year']
	}
];

export function searchSortField(sortBy: SortBy): SortField {
	switch (sortBy) {
		case 'name':
			return 'Name';
		case 'size':
			return 'Size';
		case 'modified':
			return 'ModifiedAt';
		case 'created':
			return 'CreatedAt';
		case 'type':
			return 'Type';
		default:
			return 'Relevance';
	}
}

/** A filtered view has no query to rank by, so any other order lists the largest files first. */
export function filteredSortField(sortBy: SortBy): SortField {
	const field = searchSortField(sortBy);
	return field === 'Relevance' ? 'Size' : field;
}

interface LocationLike {
	wing_path: WingPath;
}

function physical(path: WingPath | null | undefined) {
	return path && 'Physical' in path ? path.Physical : null;
}

/**
 * Root of the location that contains `path`, or null when the path is outside
 * every location. The deepest root wins for nested locations, and a root only
 * matches whole path segments, so /data/photos2 is not inside /data/photos.
 * Both separators count, for Windows paths.
 */
export function findLocationRoot(
	path: WingPath | null,
	locations: readonly LocationLike[]
): WingPath | null {
	const target = physical(path);
	if (!target) return null;

	let best: WingPath | null = null;
	let bestLength = -1;
	for (const location of locations) {
		const root = physical(location.wing_path);
		if (!root || root.device_slug !== target.device_slug) continue;
		const rootPath = root.path.replace(/[\\/]+$/, '');
		const next = target.path.charAt(rootPath.length);
		const inside =
			rootPath === '' ||
			(target.path.startsWith(rootPath) &&
				(next === '' || next === '/' || next === '\\'));
		if (inside && rootPath.length > bestLength) {
			best = location.wing_path;
			bestLength = rootPath.length;
		}
	}
	return best;
}

export interface SearchRequest {
	query: string;
	scope: SearchScope;
	currentPath: WingPath | null;
	locationRoot: WingPath | null;
	sortBy: SortBy;
	sortDirection: SortDirection;
	includeHidden: boolean;
	filters: SearchFilters;
	page: number;
}

/**
 * Builds the daemon search input for the toolbar state. Folder and location
 * scopes fall back to the whole library only when there is no folder to
 * search under, and the scope bar says so.
 */
export function buildSearchInput(request: SearchRequest): FileSearchInput {
	const parsed = parseSearch(request.query, request.filters);
	if ('error' in parsed) throw new Error(parsed.error);
	const scopePath =
		request.scope === 'folder'
			? request.currentPath
			: request.scope === 'location'
				? request.locationRoot
				: null;

	const {contentTypes = [], fileTypes = [], size, modified} = request.filters;
	const sizePreset = SEARCH_SIZE_PRESETS.find((p) => p.preset === size);

	return {
		query: parsed.text,
		scope: scopePath ? {Path: {path: scopePath}} : 'Library',
		filters: {
			file_types: fileTypes.length > 0 ? fileTypes : null,
			tags: null,
			date_range: modified
				? {field: 'ModifiedAt', start: modified.since, end: null}
				: null,
			size_range: sizePreset
				? {min: sizePreset.min, max: sizePreset.max}
				: null,
			locations: null,
			content_types: contentTypes.length > 0 ? contentTypes : null,
			favorite: null,
			include_hidden: request.includeHidden,
			include_archived: null,
			at_risk: null,
			on_volumes: null,
			not_on_volumes: null,
			min_volume_count: null,
			max_volume_count: null,
			...parsed.typed
		},
		mode: !parsed.text
			? 'Fast'
			: request.filters.semantic
				? 'Semantic'
				: 'Normal',
		sort:
			request.filters.byTopic || request.filters.semantic
				? {field: 'Relevance', direction: 'Desc'}
				: {
						field: searchSortField(request.sortBy),
						direction: request.sortDirection
					},
		pagination: {
			limit: SEARCH_PAGE_SIZE + 1,
			offset: request.page * SEARCH_PAGE_SIZE
		}
	};
}

export function searchAvailability(
	location?: Pick<Location, 'index_mode' | 'is_available' | 'scan_state'>
) {
	if (!location || location.index_mode === 'None') return 'unindexed';
	if (!location.is_available) return 'offline';
	if (location.scan_state !== 'Completed') return 'partial';
	return location.index_mode === 'Deep' ? 'deep' : 'names';
}

type SyntaxErrorKey = 'syntax' | 'range' | 'conflict' | 'keyword';
type Parsed =
	| {error: SyntaxErrorKey}
	| {
			text: string;
			typed: Partial<FileSearchInput['filters']>;
			terms: string[];
	  };

function bytes(value: string) {
	const match = /^(\d+)(b|kb|mb|gb)?$/i.exec(value);
	if (!match) return NaN;
	const n =
		Number(match[1]) *
		1024 ** ['b', 'kb', 'mb', 'gb'].indexOf(match[2]?.toLowerCase() ?? 'b');
	return Number.isSafeInteger(n) ? n : NaN;
}

function day(value: string, end: boolean) {
	if (!/^\d{4}-\d\d-\d\d$/.test(value)) return null;
	const date = new Date(value);
	if (!Number.isFinite(+date) || !date.toISOString().startsWith(value))
		return null;
	if (end) date.setUTCHours(23, 59, 59, 999);
	return date.toISOString();
}

export function parseSearch(query: string, filters: SearchFilters): Parsed {
	const tokens = query.match(/"(?:\\.|[^"\\])*"(?=\s|$)|\S+/g) ?? [];
	const typed: Partial<FileSearchInput['filters']> = {};
	const terms: string[] = [];
	const words: string[] = [];
	let needsTerm = true;
	let negative = false;
	let expression = false;
	let count = 0;
	for (const token of tokens) {
		const [key, value] = token.split(/:(.*)/);
		if (value !== undefined && ['kind', 'size', 'date'].includes(key)) {
			if (negative || (needsTerm && words.length))
				return {error: 'syntax'};
			terms.push(token);
			if (key === 'kind') {
				const item = SEARCH_CONTENT_KINDS.find(
					(item) => item.kind === value
				);
				if (!item) return {error: 'syntax'};
				if (
					typed.content_types ||
					(filters.contentTypes?.length &&
						!filters.contentTypes.includes(item.kind))
				)
					return {error: 'conflict'};
				typed.content_types = [item.kind];
			} else {
				const parts = value.split('..');
				if (parts.length > 2 || !parts.some(Boolean))
					return {error: 'range'};
				const [left, right = left] = parts;
				if (key === 'size') {
					if (typed.size_range || filters.size)
						return {error: 'conflict'};
					const min = left ? bytes(left) : null;
					const max = right ? bytes(right) : null;
					if (
						Number.isNaN(min) ||
						Number.isNaN(max) ||
						(min !== null && max !== null && min > max)
					)
						return {error: 'range'};
					typed.size_range = {min, max};
				} else {
					if (typed.date_range || filters.modified)
						return {error: 'conflict'};
					const start = day(left, false);
					const end = day(right, true);
					if (
						(left && !start) ||
						(right && !end) ||
						(start && end && start > end)
					)
						return {error: 'range'};
					typed.date_range = {field: 'ModifiedAt', start, end};
				}
			}
			continue;
		}
		words.push(token);
		if (token === 'OR' || token === 'AND') {
			if (needsTerm) return {error: 'syntax'};
			needsTerm = expression = true;
		} else if (token === 'NOT') {
			if (negative) return {error: 'syntax'};
			needsTerm = negative = expression = true;
		} else {
			if (token.includes('"')) {
				if (
					!/^"(?:\\.|[^"\\])+"$/.test(token) ||
					!token.slice(1, -1).trim()
				)
					return {error: 'syntax'};
				expression = true;
			}
			count++;
			negative = needsTerm = false;
		}
	}
	if ((words.length && needsTerm) || (expression && count > 32))
		return {error: 'syntax'};
	if (filters.semantic && (expression || !words.length))
		return {error: 'keyword'};
	return {text: terms.length ? words.join(' ') : query, typed, terms};
}
