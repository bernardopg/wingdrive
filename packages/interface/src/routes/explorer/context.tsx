import type {
	SearchFilters as ApiSearchFilters,
	ContentKind,
	Device,
	DirectorySortBy,
	File,
	ListLibraryDevicesInput,
	MediaSortBy,
	SortDirection,
	WingPath
} from '@wingdrive/ts-client';
import {
	useSortPreferencesStore,
	useViewPreferencesStore
} from '@wingdrive/ts-client';
import {
	createContext,
	useCallback,
	useContext,
	useEffect,
	useLayoutEffect,
	useMemo,
	useReducer,
	useRef,
	useState,
	type ReactNode
} from 'react';
import {useLocation, useNavigate, useNavigationType} from 'react-router';
import type {
	SortBy as TabSortBy,
	ViewMode as TabViewMode
} from '../../components/TabManager/TabManagerContext';
import {usePane} from '../../components/TabManager/PaneContext';
import {useTabManager} from '../../components/TabManager/useTabManager';
import {useNormalizedQuery} from '../../contexts/WingDriveContext';
import {MIN_SPLIT_WITH_PANEL_WIDTH, useCompactPanel} from '../../stores/panelWidths';
import {SelectionContext} from './SelectionContext';
import {effectiveViewMode} from './views/effectiveViewMode';
import {wingPathFromParam} from './wingPathParam';

export type SortBy = DirectorySortBy | MediaSortBy;

/**
 * Direction actually applied for a sort key. Mirrors the core default:
 * names ascend, dates and sizes show the newest and largest first.
 */
export function effectiveSortDirection(
	sortBy: SortBy,
	direction: SortDirection | null | undefined
): SortDirection {
	if (direction) return direction;
	return sortBy === 'name' || sortBy === 'type' ? 'Asc' : 'Desc';
}
export type ViewMode =
	'grid' | 'list' | 'media' | 'column' | 'size' | 'knowledge';

export interface ViewSettings {
	gridSize: number;
	gapSize: number;
	showFileSize: boolean;
	calculateFolderSizes: boolean;
	showHiddenFiles: boolean;
	columnWidth: number;
	foldersFirst: boolean;
	groupItems: boolean;
	sizeViewItemLimit: number;
}

export type SearchScope = 'folder' | 'location' | 'library';

export type SearchSizePreset = 'tiny' | 'small' | 'medium' | 'huge';
export type SearchDatePreset = 'day' | 'week' | 'month' | 'year';

export interface SearchFilters {
	byTopic?: boolean;
	semantic?: boolean;
	contentTypes?: ContentKind[];
	fileTypes?: string[];
	size?: SearchSizePreset;
	/** `since` is fixed when the pill is picked, so the query input stays stable. */
	modified?: {preset: SearchDatePreset; since: string};
	/** Unset follows the Show Hidden Files view setting. */
	includeHidden?: boolean;
}

export type ExplorerMode =
	| {type: 'browse'}
	| {type: 'search'; query: string; scope: SearchScope; pinned?: WingPath}
	| {type: 'recents'}
	| {type: 'tag'; tagId: string}
	| {type: 'filtered'; filters: ApiSearchFilters; label: string};

export type NavigationTarget =
	| {type: 'path'; path: WingPath}
	| {
			type: 'view';
			view: string;
			id?: string;
			params?: Record<string, string>;
	  };

function targetToKey(target: NavigationTarget): string {
	if (target.type === 'path') {
		const p = target.path;
		if ('Physical' in p && p.Physical) {
			return `path:${p.Physical.device_slug}:${p.Physical.path}`;
		}
		if ('Virtual' in p && p.Virtual) {
			return `path:virtual:${p.Virtual}`;
		}
		return `path:${JSON.stringify(p)}`;
	}
	return `view:${target.view}:${target.id || ''}`;
}

function targetsEqual(
	a: NavigationTarget | null,
	b: NavigationTarget | null
): boolean {
	if (a === null || b === null) return a === b;
	return targetToKey(a) === targetToKey(b);
}

interface UIState {
	viewSettings: ViewSettings;
	sidebarVisible: boolean;
	inspectorVisible: boolean;
	quickPreviewFileId: string | null;
	tagModeActive: boolean;
	mode: ExplorerMode;
	searchFilters: SearchFilters;
	searchPage: number;
}

type UIAction =
	| {type: 'SET_VIEW_SETTINGS'; settings: Partial<ViewSettings>}
	| {type: 'SET_SIDEBAR_VISIBLE'; visible: boolean}
	| {type: 'SET_INSPECTOR_VISIBLE'; visible: boolean}
	| {type: 'SET_QUICK_PREVIEW'; fileId: string | null}
	| {type: 'SET_TAG_MODE'; active: boolean}
	| {type: 'ENTER_SEARCH_MODE'; query: string; scope?: SearchScope; pinned?: WingPath}
	| {type: 'EXIT_SEARCH_MODE'}
	| {type: 'ENTER_RECENTS_MODE'}
	| {type: 'EXIT_RECENTS_MODE'}
	| {type: 'ENTER_FILTERED_MODE'; filters: ApiSearchFilters; label: string}
	| {type: 'EXIT_FILTERED_MODE'}
	| {type: 'ENTER_TAG_MODE'; tagId: string}
	| {type: 'EXIT_TAG_MODE'}
	| {type: 'SET_SEARCH_FILTERS'; filters: SearchFilters}
	| {type: 'SET_SEARCH_PAGE'; page: number};

const defaultViewSettings: ViewSettings = {
	gridSize: 120,
	gapSize: 16,
	showFileSize: true,
	calculateFolderSizes: false,
	showHiddenFiles: false,
	columnWidth: 256,
	foldersFirst: false,
	groupItems: false,
	sizeViewItemLimit: 500
};

function uiReducer(state: UIState, action: UIAction): UIState {
	switch (action.type) {
		case 'SET_VIEW_SETTINGS':
			return {
				...state,
				viewSettings: {...state.viewSettings, ...action.settings}
			};

		case 'SET_SIDEBAR_VISIBLE':
			return {...state, sidebarVisible: action.visible};

		case 'SET_INSPECTOR_VISIBLE':
			return {...state, inspectorVisible: action.visible};

		case 'SET_QUICK_PREVIEW':
			return {...state, quickPreviewFileId: action.fileId};

		case 'SET_TAG_MODE':
			return {...state, tagModeActive: action.active};

		case 'ENTER_SEARCH_MODE':
			// Typing refines the query; it must not reset the scope the user picked.
			return {
				...state,
				mode: {
					type: 'search',
					query: action.query,
					pinned: action.pinned ?? (!action.scope && state.mode.type === 'search' ? state.mode.pinned : undefined),
					scope:
						action.scope ??
						(state.mode.type === 'search' ? state.mode.scope : 'folder')
				},
				searchPage: 0
			};

		case 'EXIT_SEARCH_MODE':
			return {
				...state,
				mode: {type: 'browse'},
				searchFilters: {},
				searchPage: 0
			};

		case 'ENTER_RECENTS_MODE':
			return {
				...state,
				mode: {type: 'recents'}
			};

		case 'EXIT_RECENTS_MODE':
			return {
				...state,
				mode: {type: 'browse'}
			};

		case 'ENTER_FILTERED_MODE':
			return {
				...state,
				mode: {
					type: 'filtered',
					filters: action.filters,
					label: action.label
				},
				searchPage: 0
			};

		case 'EXIT_FILTERED_MODE':
			return {
				...state,
				mode: {type: 'browse'},
				searchPage: 0
			};

		case 'ENTER_TAG_MODE':
			return {
				...state,
				mode: {type: 'tag', tagId: action.tagId}
			};

		case 'EXIT_TAG_MODE':
			return {
				...state,
				mode: {type: 'browse'}
			};

		case 'SET_SEARCH_FILTERS':
			return {
				...state,
				searchFilters: action.filters,
				searchPage: 0
			};

		case 'SET_SEARCH_PAGE':
			return {...state, searchPage: Math.max(0, action.page)};

		default:
			return state;
	}
}

const initialUIState: UIState = {
	viewSettings: defaultViewSettings,
	sidebarVisible: true,
	inspectorVisible: true,
	quickPreviewFileId: null,
	tagModeActive: false,
	mode: {type: 'browse'},
	searchFilters: {},
	searchPage: 0
};

export function targetToUrl(target: NavigationTarget): string {
	if (target.type === 'path') {
		const encoded = encodeURIComponent(JSON.stringify(target.path));
		return `/explorer?path=${encoded}`;
	}

	const params = new URLSearchParams({view: target.view});
	if (target.id) params.set('id', target.id);
	if (target.params) {
		Object.entries(target.params).forEach(([k, v]) => params.set(k, v));
	}
	return `/explorer?${params.toString()}`;
}

function urlToTarget(search: string): NavigationTarget | null {
	const params = new URLSearchParams(search);

	const pathParam = params.get('path');
	if (pathParam) {
		const path = wingPathFromParam(pathParam);
		return path ? {type: 'path', path} : null;
	}

	const view = params.get('view');
	if (view) {
		const id = params.get('id') || undefined;
		// fromEntries defines own properties, so a `__proto__` key cannot reach the prototype.
		const extraParams: Record<string, string> = Object.fromEntries(
			[...params].filter(([k]) => k !== 'view' && k !== 'id')
		);
		return {
			type: 'view',
			view,
			id,
			params:
				Object.keys(extraParams).length > 0 ? extraParams : undefined
		};
	}

	return null;
}

function getWingItemKey(pathname: string, search: string): string {
	if (pathname === '/') return 'overview';
	if (pathname === '/recents') return 'recents';
	if (pathname === '/favorites') return 'favorites';
	if (pathname === '/file-kinds') return 'file-kinds';
	if (pathname.startsWith('/tag/')) return `tag:${pathname.slice(5)}`;
	if (pathname === '/explorer' && search) return `explorer:${search}`;
	return pathname;
}

function getPathKey(target: NavigationTarget | null): string {
	if (!target) return 'null';
	return targetToKey(target);
}

interface ExplorerContextValue {
	currentTarget: NavigationTarget | null;
	currentPath: WingPath | null;
	currentView: {
		view: string;
		id?: string;
		params?: Record<string, string>;
	} | null;

	navigateToPath: (path: WingPath) => void;
	navigateToView: (
		view: string,
		id?: string,
		params?: Record<string, string>
	) => void;
	goBack: () => void;
	goForward: () => void;
	canGoBack: boolean;
	canGoForward: boolean;

	viewMode: ViewMode;
	setViewMode: (mode: ViewMode) => void;
	sortBy: SortBy;
	/** Selecting the active sort again flips its direction. */
	setSortBy: (sort: SortBy) => void;
	sortDirection: SortDirection;
	viewSettings: ViewSettings;
	setViewSettings: (settings: Partial<ViewSettings>) => void;

	// Column view state (per-tab, stored in TabManager)
	columnStack: WingPath[];
	setColumnStack: (columns: WingPath[]) => void;

	/**
	 * Where this visit to the collection was left: the top for a new one, and the
	 * old place after going back. The tab keeps the last one for a restart.
	 */
	scrollPosition: {top: number; left: number};
	setScrollPosition: (pos: {top: number; left: number}) => void;

	// Size view transform (per-tab, stored in TabManager)
	sizeViewTransform: {k: number; x: number; y: number};
	setSizeViewTransform: (transform: {
		k: number;
		x: number;
		y: number;
	}) => void;

	sidebarVisible: boolean;
	setSidebarVisible: (visible: boolean) => void;
	inspectorVisible: boolean;
	setInspectorVisible: (visible: boolean) => void;

	quickPreviewFileId: string | null;
	openQuickPreview: (fileId: string) => void;
	closeQuickPreview: () => void;

	/**
	 * Files the active view displays, in display order. Every file command,
	 * select-all, typeahead and Quick Preview navigation reads this list, so
	 * the selection can never reach entries the user cannot see.
	 */
	currentFiles: File[];
	/**
	 * `unfilteredCount` is the view's listing size before the folder filter narrowed it.
	 * `listedFiles` are the entries of the folder itself when `files` also holds rows
	 * of expanded subfolders (list view); omitted, they are `files`.
	 */
	setCurrentFiles: (files: File[], unfilteredCount?: number, listedFiles?: File[]) => void;
	/** Size of the active view's listing before the folder filter, or null when nothing is filtered out. */
	unfilteredFileCount: number | null;
	/** `currentFiles` without the rows of expanded subfolders; what item counts describe. */
	listedFiles: File[];

	/**
	 * Directory that New Folder, Paste and external drops write into. It is
	 * the folder of the active column in column view, the current folder when
	 * browsing, and null when the view shows a collection without a single
	 * parent (search, recents, tags, filters and device/volume listings).
	 */
	operationalPath: WingPath | null;
	setActiveColumnPath: (path: WingPath | null) => void;

	/**
	 * Name filter over the folder being browsed, or null when the filter bar is
	 * closed. It belongs to the tab and location it was typed in, so navigating
	 * or switching tabs drops it.
	 */
	folderFilter: string | null;
	setFolderFilter: (text: string | null) => void;

	tagModeActive: boolean;
	setTagModeActive: (active: boolean) => void;

	mode: ExplorerMode;
	/** Keeps the current scope when none is given and search is already open. */
	enterSearchMode: (query: string, scope?: SearchScope, pinned?: WingPath) => void;
	exitSearchMode: () => void;
	enterRecentsMode: () => void;
	exitRecentsMode: () => void;
	enterFilteredMode: (filters: ApiSearchFilters, label: string) => void;
	exitFilteredMode: () => void;
	enterTagMode: (tagId: string) => void;
	exitTagMode: () => void;
	searchFilters: SearchFilters;
	setSearchFilters: (filters: SearchFilters) => void;
	searchPage: number;
	setSearchPage: (page: number) => void;

	devices: Map<string, Device>;

	loadPreferencesForWingItem: (id: string) => void;

	// Tab info
	activeTabId: string;
}

const ExplorerContext = createContext<ExplorerContextValue | null>(null);

const NO_FILES: File[] = [];

const TOP = {top: 0, left: 0};
/** Scroll positions by visit, which is a history entry and the collection it shows. */
const visitedPositions = new Map<string, {top: number; left: number}>();

/**
 * Whether two lists hold the same file objects in the same order. Views
 * publish a fresh array on most renders; republishing an equal one would
 * render the whole Explorer again for nothing, or forever if the view's
 * next render builds yet another array.
 */
export function sameFiles(a: File[], b: File[]): boolean {
	return a === b || (a.length === b.length && a.every((file, i) => file === b[i]));
}

interface ExplorerProviderProps {
	children: ReactNode;
	/** Reserved for Phase 2: Will control whether this tab's context should process events/updates */
	isActiveTab?: boolean;
}

export function ExplorerProvider({
	children,
	isActiveTab: _isActiveTab = true
}: ExplorerProviderProps) {
	const routerNavigate = useNavigate();
	const location = useLocation();
	const viewPrefs = useViewPreferencesStore();
	const sortPrefs = useSortPreferencesStore();

	// Get per-tab state from TabManager
	const {activeTabId, tabs, getExplorerState, updateExplorerState} =
		useTabManager();

	// Memoize tabState to ensure it updates when activeTabId or explorerStates change
	const tabState = useMemo(
		() => getExplorerState(activeTabId),
		[activeTabId, getExplorerState]
	);

	const [uiState, uiDispatch] = useReducer(uiReducer, initialUIState);

	// Parse columnStack from TabManager (stored as JSON strings)
	// Must depend on activeTabId to recalculate when switching tabs
	const columnStack = useMemo((): WingPath[] => {
		if (!tabState.columnStack || tabState.columnStack.length === 0) {
			return [];
		}
		try {
			return tabState.columnStack.map((s) => JSON.parse(s) as WingPath);
		} catch {
			return [];
		}
	}, [activeTabId, tabState.columnStack]);

	const setColumnStack = useCallback(
		(columns: WingPath[]) => {
			updateExplorerState(activeTabId, {
				columnStack: columns.map((c) => JSON.stringify(c))
			});
		},
		[activeTabId, updateExplorerState]
	);

	const sizeViewTransform = useMemo(
		() => tabState.sizeViewTransform ?? {k: 1, x: 0, y: 0},
		[activeTabId, tabState.sizeViewTransform]
	);

	const setSizeViewTransform = useCallback(
		(transform: {k: number; x: number; y: number}) => {
			updateExplorerState(activeTabId, {
				sizeViewTransform: transform
			});
		},
		[activeTabId, updateExplorerState]
	);

	const currentTarget = useMemo(
		() => urlToTarget(location.search),
		[location.search]
	);
	const tab = tabs.find((tab) => tab.id === activeTabId);
	const canGoBack = (tab?.historyIndex ?? 0) > 0;
	const canGoForward =
		(tab?.historyIndex ?? 0) < (tab?.history?.length ?? 1) - 1;

	const currentPath = useMemo(() => {
		if (currentTarget?.type === 'path') return currentTarget.path;
		return null;
	}, [currentTarget]);

	const currentView = useMemo(() => {
		if (currentTarget?.type === 'view') {
			return {
				view: currentTarget.view,
				id: currentTarget.id,
				params: currentTarget.params
			};
		}
		return null;
	}, [currentTarget]);

	// Views publish their collection from effects, after a navigation already
	// rendered. Stamping each publication with the view it came from keeps the
	// previous folder's files from answering for the new one in between.
	const collectionKey = [
		activeTabId,
		location.pathname,
		location.search,
		tabState.viewMode,
		uiState.mode.type,
		uiState.mode.type === 'search'
			? `${uiState.mode.scope}:${uiState.mode.query}:${uiState.searchPage}:${JSON.stringify(uiState.searchFilters)}`
			: uiState.mode.type === 'tag'
				? uiState.mode.tagId
				: uiState.mode.type === 'filtered'
					? `${uiState.mode.label}:${uiState.searchPage}`
					: ''
	].join('|');
	const collectionKeyRef = useRef(collectionKey);
	collectionKeyRef.current = collectionKey;

	const visit = `${location.key}|${collectionKey}`;
	const navigationType = useNavigationType();
	const {scrollTop, scrollLeft, scrollCollection} = tabState;
	const scrollPosition = useMemo(() => {
		const visited = visitedPositions.get(visit);
		if (visited) return visited;
		// A restored tab has new history entries, so it finds its place by the collection.
		return navigationType === 'POP' && scrollCollection === collectionKey
			? {top: scrollTop, left: scrollLeft}
			: TOP;
	}, [visit, navigationType, collectionKey, scrollTop, scrollLeft, scrollCollection]);

	const setScrollPosition = useCallback(
		(pos: {top: number; left: number}) => {
			visitedPositions.set(visit, pos);
			updateExplorerState(activeTabId, {
				scrollTop: pos.top,
				scrollLeft: pos.left,
				scrollCollection: collectionKey
			});
		},
		[visit, collectionKey, activeTabId, updateExplorerState]
	);

	const [publishedFiles, setPublishedFiles] = useState<{
		key: string;
		files: File[];
		listed: File[];
		total: number | null;
	}>({key: '', files: NO_FILES, listed: NO_FILES, total: null});
	const setCurrentFiles = useCallback(
		(files: File[], unfilteredCount?: number, listedFiles?: File[]) => {
			const key = collectionKeyRef.current;
			const total = unfilteredCount ?? null;
			const listed = listedFiles ?? files;
			setPublishedFiles((prev) =>
				prev.key === key &&
				prev.total === total &&
				sameFiles(prev.files, files) &&
				sameFiles(prev.listed, listed)
					? prev
					: {key, files, listed, total}
			);
		},
		[]
	);
	const isCurrentPublication = publishedFiles.key === collectionKey;
	const currentFiles = isCurrentPublication ? publishedFiles.files : NO_FILES;
	const listedFiles = isCurrentPublication ? publishedFiles.listed : NO_FILES;
	const unfilteredFileCount = isCurrentPublication ? publishedFiles.total : null;

	const [publishedColumn, setPublishedColumn] = useState<{
		key: string;
		path: WingPath | null;
	}>({key: '', path: null});
	const setActiveColumnPath = useCallback((path: WingPath | null) => {
		const key = collectionKeyRef.current;
		setPublishedColumn((prev) =>
			prev.key === key && prev.path === path ? prev : {key, path}
		);
	}, []);

	const filterKey = `${activeTabId}|${location.pathname}|${location.search}`;
	const filterKeyRef = useRef(filterKey);
	filterKeyRef.current = filterKey;
	const [typedFilter, setTypedFilter] = useState<{
		key: string;
		text: string | null;
	}>({key: '', text: null});
	const setFolderFilter = useCallback((text: string | null) => {
		setTypedFilter({key: filterKeyRef.current, text});
	}, []);
	const folderFilter = typedFilter.key === filterKey ? typedFilter.text : null;

	const operationalPath = useMemo((): WingPath | null => {
		if (uiState.mode.type !== 'browse' || !currentPath) return null;
		if (tabState.viewMode === 'column') {
			return publishedColumn.key === collectionKey
				? publishedColumn.path
				: null;
		}
		return currentPath;
	}, [
		uiState.mode.type,
		currentPath,
		tabState.viewMode,
		publishedColumn,
		collectionKey
	]);

	// Reconcile only when the displayed collection changes. Reconciling on
	// every selection change raced column view, which publishes the clicked
	// column's files one effect after the click selected one of them.
	const selection = useContext(SelectionContext);
	const restoreSelectionRef = useRef(selection?.restoreSelectionFromFiles);
	restoreSelectionRef.current = selection?.restoreSelectionFromFiles;
	useEffect(() => {
		restoreSelectionRef.current?.(currentFiles);
	}, [currentFiles]);

	const devicesQuery = useNormalizedQuery<ListLibraryDevicesInput, Device[]>({
		query: 'devices.list',
		input: {include_offline: true, include_details: false},
		resourceType: 'device'
	});

	const devices = useMemo(() => {
		const list = devicesQuery.data ?? [];
		return new Map(list.map((d) => [d.id, d]));
	}, [devicesQuery.data]);

	const pathKey = getPathKey(currentTarget);

	const navigateToPath = useCallback(
		(path: WingPath) => {
			const target: NavigationTarget = {type: 'path', path};
			routerNavigate(targetToUrl(target));
			// Exit special modes when navigating to a path
			uiDispatch({type: 'EXIT_SEARCH_MODE'});
			uiDispatch({type: 'EXIT_TAG_MODE'});
		},
		[routerNavigate]
	);

	const navigateToView = useCallback(
		(view: string, id?: string, params?: Record<string, string>) => {
			const target: NavigationTarget = {type: 'view', view, id, params};
			routerNavigate(targetToUrl(target));
			// Exit special modes when navigating
			uiDispatch({type: 'EXIT_SEARCH_MODE'});
			uiDispatch({type: 'EXIT_TAG_MODE'});
		},
		[routerNavigate]
	);

	const goBack = useCallback(() => {
		if (canGoBack) void routerNavigate(-1);
	}, [canGoBack, routerNavigate]);
	const goForward = useCallback(() => {
		if (canGoForward) void routerNavigate(1);
	}, [canGoForward, routerNavigate]);

	const wingKey = getWingItemKey(location.pathname, location.search);

	// View settings from TabManager (per-tab)
	const viewMode = effectiveViewMode(
		tabState.viewMode as ViewMode,
		import.meta.env.DEV
	);
	const sortByValue = tabState.sortBy as SortBy;
	const sortDirection = effectiveSortDirection(
		sortByValue,
		tabState.sortDirection
	);
	const viewSettings: ViewSettings = useMemo(
		() => ({
			gridSize: tabState.gridSize,
			gapSize: tabState.gapSize,
			foldersFirst: tabState.foldersFirst,
			groupItems: tabState.groupItems,
			showHiddenFiles: tabState.showHiddenFiles,
			showFileSize: uiState.viewSettings.showFileSize,
			calculateFolderSizes: uiState.viewSettings.calculateFolderSizes,
			columnWidth: uiState.viewSettings.columnWidth,
			sizeViewItemLimit: uiState.viewSettings.sizeViewItemLimit
		}),
		[
			activeTabId,
			tabState.gridSize,
			tabState.gapSize,
			tabState.foldersFirst,
			tabState.groupItems,
			tabState.showHiddenFiles,
			uiState.viewSettings.showFileSize,
			uiState.viewSettings.calculateFolderSizes,
			uiState.viewSettings.columnWidth,
			uiState.viewSettings.sizeViewItemLimit
		]
	);

	const setViewMode = useCallback(
		(mode: ViewMode) => {
			updateExplorerState(activeTabId, {
				viewMode: mode as TabViewMode
			});
			viewPrefs.setPreferences(wingKey, {viewMode: mode});
		},
		[activeTabId, updateExplorerState, wingKey, viewPrefs]
	);

	const setSortBy = useCallback(
		(sort: SortBy) => {
			const flip: SortDirection =
				sortDirection === 'Asc' ? 'Desc' : 'Asc';
			updateExplorerState(activeTabId, {
				sortBy: sort as TabSortBy,
				sortDirection: sort === sortByValue ? flip : null
			});
			sortPrefs.setPreferences(pathKey, sort, sort === sortByValue ? flip : null);
		},
		[
			activeTabId,
			updateExplorerState,
			pathKey,
			sortPrefs,
			sortByValue,
			sortDirection
		]
	);

	const setViewSettings = useCallback(
		(settings: Partial<ViewSettings>) => {
			// Update tab state for tab-specific settings
			updateExplorerState(activeTabId, {
				gridSize: settings.gridSize ?? tabState.gridSize,
				gapSize: settings.gapSize ?? tabState.gapSize,
				foldersFirst: settings.foldersFirst ?? tabState.foldersFirst,
				groupItems: settings.groupItems ?? tabState.groupItems,
				showHiddenFiles:
					settings.showHiddenFiles ?? tabState.showHiddenFiles
			});

			// Update UI state for global settings.
			if (
				settings.showFileSize !== undefined ||
				settings.calculateFolderSizes !== undefined ||
				settings.columnWidth !== undefined ||
				settings.sizeViewItemLimit !== undefined
			) {
				uiDispatch({
					type: 'SET_VIEW_SETTINGS',
					settings
				});
			}

			// Save to preferences
			viewPrefs.setPreferences(wingKey, {
				viewSettings: {...viewSettings, ...settings}
			});
		},
		[
			activeTabId,
			updateExplorerState,
			tabState,
			wingKey,
			viewSettings,
			viewPrefs
		]
	);

	// A compact window has space for one side panel, and a cramped one for none unless you ask
	// for it. Keep wide-window preferences intact.
	const {split} = usePane();
	const roomFor = useCallback(() => {
		const width = typeof window === 'undefined' ? Infinity : window.innerWidth;
		return {compact: width < 1150, cramped: width < (split ? MIN_SPLIT_WITH_PANEL_WIDTH : 640)};
	}, [split]);
	const [compact, setCompact] = useState(() => roomFor().compact);
	const {panel, setPanel, setCramped} = useCompactPanel();
	useLayoutEffect(() => {
		const resize = () => {
			const room = roomFor();
			setCompact(room.compact);
			setCramped(room.cramped);
		};
		resize();
		window.addEventListener('resize', resize);
		return () => window.removeEventListener('resize', resize);
	}, [roomFor, setCramped]);

	const setSidebarVisible = useCallback((visible: boolean) => {
		if (compact) return setPanel(visible ? 'sidebar' : null);
		uiDispatch({type: 'SET_SIDEBAR_VISIBLE', visible});
	}, [compact, setPanel]);

	const setInspectorVisible = useCallback((visible: boolean) => {
		if (compact) return setPanel(visible ? 'inspector' : null);
		uiDispatch({type: 'SET_INSPECTOR_VISIBLE', visible});
	}, [compact, setPanel]);

	const openQuickPreview = useCallback((fileId: string) => {
		uiDispatch({type: 'SET_QUICK_PREVIEW', fileId});
	}, []);

	const closeQuickPreview = useCallback(() => {
		uiDispatch({type: 'SET_QUICK_PREVIEW', fileId: null});
	}, []);

	// Preview belongs to the collection and tab it was opened in.
	const previewPathKey = JSON.stringify(operationalPath);
	useLayoutEffect(() => {
		closeQuickPreview();
	}, [activeTabId, location.pathname, location.search, previewPathKey, closeQuickPreview]);
	const setTagModeActive = useCallback((active: boolean) => {
		uiDispatch({type: 'SET_TAG_MODE', active});
	}, []);

	const enterSearchMode = useCallback(
		(query: string, scope?: SearchScope, pinned?: WingPath) => {
			uiDispatch({type: 'ENTER_SEARCH_MODE', query, scope, pinned});
		},
		[]
	);

	const exitSearchMode = useCallback(() => {
		uiDispatch({type: 'EXIT_SEARCH_MODE'});
	}, []);

	const enterRecentsMode = useCallback(() => {
		uiDispatch({type: 'ENTER_RECENTS_MODE'});
	}, []);

	const exitRecentsMode = useCallback(() => {
		uiDispatch({type: 'EXIT_RECENTS_MODE'});
	}, []);

	const enterFilteredMode = useCallback(
		(filters: ApiSearchFilters, label: string) => {
			uiDispatch({type: 'ENTER_FILTERED_MODE', filters, label});
		},
		[]
	);

	const exitFilteredMode = useCallback(() => {
		uiDispatch({type: 'EXIT_FILTERED_MODE'});
	}, []);

	const enterTagMode = useCallback((tagId: string) => {
		uiDispatch({type: 'ENTER_TAG_MODE', tagId});
	}, []);

	const exitTagMode = useCallback(() => {
		uiDispatch({type: 'EXIT_TAG_MODE'});
	}, []);

	const setSearchFilters = useCallback((filters: SearchFilters) => {
		uiDispatch({type: 'SET_SEARCH_FILTERS', filters});
	}, []);

	const setSearchPage = useCallback((page: number) => {
		uiDispatch({type: 'SET_SEARCH_PAGE', page});
	}, []);

	const loadPreferencesForWingItem = useCallback(
		(id: string) => {
			const prefs = viewPrefs.getPreferences(id);
			if (!prefs) return;
			const settings = prefs.viewSettings;
			const mode = effectiveViewMode(prefs.viewMode, import.meta.env.DEV);
			updateExplorerState(activeTabId, {
				viewMode: mode as TabViewMode,
				gridSize: settings.gridSize ?? tabState.gridSize,
				gapSize: settings.gapSize ?? tabState.gapSize,
				foldersFirst: settings.foldersFirst ?? tabState.foldersFirst,
				groupItems: settings.groupItems ?? tabState.groupItems,
				showHiddenFiles: settings.showHiddenFiles ?? tabState.showHiddenFiles
			});
			uiDispatch({type: 'SET_VIEW_SETTINGS', settings});
		},
		[viewPrefs, activeTabId, tabState, updateExplorerState]
	);

	// Restore once on entry. Replaying the store on every edit resets a tab's sort direction.
	const restoredRoutes = useRef(new Map<string, string>());
	useEffect(() => {
		const route = JSON.stringify([wingKey, pathKey]);
		if (restoredRoutes.current.get(activeTabId) === route) return;
		for (const id of restoredRoutes.current.keys()) {
			if (!tabs.some(tab => tab.id === id)) restoredRoutes.current.delete(id);
		}
		restoredRoutes.current.set(activeTabId, route);
		loadPreferencesForWingItem(wingKey);
		const saved = sortPrefs.getPreferences(pathKey);
		if (saved && ['name', 'modified', 'size', 'type', 'created', 'datetaken'].includes(saved)) {
			const direction = sortPrefs.directions[pathKey];
			updateExplorerState(activeTabId, {
				sortBy: saved,
				sortDirection: direction === 'Asc' || direction === 'Desc' ? direction : null
			});
		}
	}, [activeTabId, tabs, wingKey, pathKey, loadPreferencesForWingItem, sortPrefs, updateExplorerState]);

	useEffect(() => {
		const media = viewMode === 'media';
		if ((media && sortByValue === 'type') || (!media && sortByValue === 'datetaken')) {
			const sort = media ? 'datetaken' : 'modified';
			updateExplorerState(activeTabId, {sortBy: sort, sortDirection: null});
			sortPrefs.setPreferences(pathKey, sort);
		}
	}, [activeTabId, viewMode, sortByValue, pathKey, sortPrefs, updateExplorerState]);

	const value = useMemo<ExplorerContextValue>(
		() => ({
			currentTarget,
			currentPath,
			currentView,
			navigateToPath,
			navigateToView,
			goBack,
			goForward,
			canGoBack,
			canGoForward,
			viewMode,
			setViewMode,
			sortBy: sortByValue,
			setSortBy,
			sortDirection,
			viewSettings,
			setViewSettings,
			columnStack,
			setColumnStack,
			scrollPosition,
			setScrollPosition,
			sizeViewTransform,
			setSizeViewTransform,
			sidebarVisible: compact ? panel === 'sidebar' : uiState.sidebarVisible,
			setSidebarVisible,
			inspectorVisible: compact ? panel === 'inspector' : uiState.inspectorVisible,
			setInspectorVisible,
			quickPreviewFileId: uiState.quickPreviewFileId,
			openQuickPreview,
			closeQuickPreview,
			currentFiles,
			setCurrentFiles,
			unfilteredFileCount,
			listedFiles,
			operationalPath,
			setActiveColumnPath,
			folderFilter,
			setFolderFilter,
			tagModeActive: uiState.tagModeActive,
			setTagModeActive,
			mode: uiState.mode,
			enterSearchMode,
			exitSearchMode,
			enterRecentsMode,
			exitRecentsMode,
			enterFilteredMode,
			exitFilteredMode,
			enterTagMode,
			exitTagMode,
			searchFilters: uiState.searchFilters,
			setSearchFilters,
			searchPage: uiState.searchPage,
			setSearchPage,
			devices,
			loadPreferencesForWingItem,
			activeTabId
		}),
		[
			currentTarget,
			currentPath,
			currentView,
			navigateToPath,
			navigateToView,
			goBack,
			goForward,
			canGoBack,
			canGoForward,
			viewMode,
			setViewMode,
			sortByValue,
			setSortBy,
			sortDirection,
			viewSettings,
			setViewSettings,
			columnStack,
			setColumnStack,
			scrollPosition,
			setScrollPosition,
			sizeViewTransform,
			setSizeViewTransform,
			uiState.sidebarVisible,
			compact,
			panel,
			setSidebarVisible,
			uiState.inspectorVisible,
			setInspectorVisible,
			uiState.quickPreviewFileId,
			openQuickPreview,
			closeQuickPreview,
			currentFiles,
			setCurrentFiles,
			unfilteredFileCount,
			listedFiles,
			operationalPath,
			setActiveColumnPath,
			folderFilter,
			setFolderFilter,
			uiState.tagModeActive,
			setTagModeActive,
			uiState.mode,
			enterSearchMode,
			exitSearchMode,
			enterRecentsMode,
			exitRecentsMode,
			enterFilteredMode,
			exitFilteredMode,
			enterTagMode,
			exitTagMode,
			uiState.searchFilters,
			setSearchFilters,
			uiState.searchPage,
			setSearchPage,
			devices,
			loadPreferencesForWingItem,
			activeTabId
		]
	);

	return (
		<ExplorerContext.Provider value={value}>
			{children}
		</ExplorerContext.Provider>
	);
}

export function useExplorer(): ExplorerContextValue {
	const context = useContext(ExplorerContext);
	if (!context) {
		throw new Error('useExplorer must be used within an ExplorerProvider');
	}
	return context;
}

/**
 * Null-safe variant for components that also render outside the explorer
 * (e.g. the pop-out inspector window), where explorer-bound actions should
 * disappear instead of crashing.
 */
export function useOptionalExplorer(): ExplorerContextValue | null {
	return useContext(ExplorerContext);
}

export {
	getWingItemKey,
	getWingItemKey as getWingItemKeyFromRoute,
	targetToKey,
	targetsEqual
};

export type VirtualView = {
	view: string;
	id?: string;
	params?: Record<string, string>;
};
