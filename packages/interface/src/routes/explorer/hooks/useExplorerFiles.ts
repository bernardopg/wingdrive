import { useSearchAvailability } from "./useSearchAvailability";
import type {
	DirectorySortBy,
	File,
	FileSearchInput,
	FileSearchOutput,
	VcsStatusOutput,
} from "@wingdrive/ts-client";
import { backgroundSearch, withDirectorySizes } from "@wingdrive/ts-client";
import { useEffect, useMemo } from "react";
import { useSearchParams } from "react-router";
import {
	useLibraryQuery,
	useNormalizedQuery,
} from "../../../contexts/WingDriveContext";
import { useExplorer } from "../context";
import {
	buildSearchInput, parseSearch,
	MIN_SEARCH_LENGTH,
	SEARCH_PAGE_SIZE,
} from "./searchQuery";
import { useStickyError } from "./useStickyError";
import { useVirtualListing } from "./useVirtualListing";

const RECENTS_PAGE_SIZE = 100;
/** The most files the daemon returns for one page. */
const FILTERED_PAGE_SIZE = 1000;

export type FileSource =
	"search" | "virtual" | "directory" | "recents" | "filtered" | "tag";

export interface ExplorerFilesResult {
	files: File[];
	isLoading: boolean;
	error: Error | null;
	source: FileSource;
	hasMore?: boolean;
	page?: number;
	/** The chosen search scope had no folder to search under, so the whole library was searched. */
	searchScopeFallback?: boolean;
	/** Match count of a search or a filtered view before pagination. */
	totalFound?: number;
	searchPending?: boolean;
	/** Search facets over the whole match set, for the refinement pills. */
	facets?: FileSearchOutput["facets"];
	/** Git state of the folder's entries, set only for directory listings. */
	vcsStatus?: VcsStatusOutput;
}

/**
 * Centralized hook for fetching files in the explorer.
 *
 * Handles file sources with priority:
 * 1. Filtered mode (e.g. redundancy views with pre-applied SearchFilters)
 * 2. Tag mode (when viewing files by tag)
 * 3. Search results (when in search mode)
 * 4. Recents (when in recents mode)
 * 5. Virtual listings (devices/volumes/locations)
 * 6. Directory listings (normal file browsing)
 */
export function useExplorerFiles(): ExplorerFilesResult {
	const explorer = useExplorer();
	const [searchParams] = useSearchParams();
	const requestedPage = Number(searchParams.get("page") ?? 0);
	const recentsPage = Number.isSafeInteger(requestedPage) &&
		requestedPage >= 0 &&
		requestedPage <= Math.floor(0xffffffff / RECENTS_PAGE_SIZE)
		? requestedPage
		: 0;
	const {
		mode,
		currentPath,
		sortBy,
		sortDirection,
		viewSettings,
		searchFilters,
		searchPage,
	} = explorer;

	// Check for virtual listing first
	const { files: virtualFiles, isVirtualView } = useVirtualListing();

	// Check mode types
	const isSearchMode = mode.type === "search";
	const isRecentsMode = mode.type === "recents";
	const isFilteredMode = mode.type === "filtered";
	const isTagMode = mode.type === "tag";

	// Location scope searches under the root of the location being browsed.
	const isLocationScope = isSearchMode && mode.type === "search" && mode.scope === "location";
	const searchPath = mode.type === "search" ? mode.pinned ?? currentPath : currentPath;
	const { root, ready, availability } = useSearchAvailability(searchPath, isSearchMode);
	const locationRoot = mode.type === "search" ? mode.pinned ?? root : root;
	const keywordOnly = mode.type === "search" && mode.scope !== "library" &&
		(mode.scope === "folder" || !!locationRoot) &&
		(availability === "unindexed" || availability === "unknown");

	const searchQueryInput = useMemo<FileSearchInput | null>(() => {
		if (mode.type !== "search") return null;
		const filters = keywordOnly ? { ...searchFilters, semantic: false, byTopic: false } : searchFilters;
		if ("error" in parseSearch(mode.query, filters)) return null;
		return buildSearchInput({
			query: mode.query,
			scope: mode.scope,
			currentPath: searchPath,
			locationRoot,
			sortBy,
			sortDirection,
			includeHidden: searchFilters.includeHidden ?? viewSettings.showHiddenFiles,
			filters,
			page: searchPage,
		});
	}, [
		mode,
		searchPath,
		locationRoot,
		keywordOnly,
		sortBy,
		sortDirection,
		viewSettings.showHiddenFiles,
		searchFilters,
		searchPage,
	]);

	// Build filtered query input (pre-applied SearchFilters, e.g. redundancy views)
	const filteredQueryInput = useMemo<FileSearchInput | null>(() => {
		if (!isFilteredMode || mode.type !== "filtered") return null;

		const searchSortField = (() => {
			if (!sortBy) return "Size" as const;
			const sortMap: Record<
				string,
				"Relevance" | "Name" | "Size" | "ModifiedAt" | "CreatedAt"
			> = {
				name: "Name",
				size: "Size",
				modified: "ModifiedAt",
				type: "Size",
			};
			return sortMap[sortBy] || "Size";
		})();

		return {
			query: "",
			scope: "Library",
			filters: mode.filters,
			mode: "Fast",
			sort: {
				field: searchSortField,
				direction: sortDirection,
			},
			pagination: {
				limit: FILTERED_PAGE_SIZE,
				offset: searchPage * FILTERED_PAGE_SIZE,
			},
		};
	}, [isFilteredMode, mode, sortBy, sortDirection, searchPage]);

	// Build recents query input
	const recentsQueryInput = useMemo<FileSearchInput | null>(() => {
		if (!isRecentsMode) return null;

		return {
			query: "", // Empty query to match all files
			scope: "Library",
			filters: {
				file_types: null,
				tags: null,
				date_range: null,
				size_range: null,
				locations: null,
				content_types: null,
				favorite: null,
				include_hidden: null,
				include_archived: null,
				at_risk: null,
				on_volumes: null,
				not_on_volumes: null,
				min_volume_count: null,
				max_volume_count: null,
			},
			mode: "Fast", // Fast mode since we're just sorting by indexed_at
			sort: {
				field: "IndexedAt", // Sort by when files were indexed
				direction: "Desc", // Most recent first
			},
			pagination: {
				limit: RECENTS_PAGE_SIZE + 1,
				offset: recentsPage * RECENTS_PAGE_SIZE,
			},
		};
	}, [isRecentsMode, recentsPage]);

	// Search query
	const searchQuery = useNormalizedQuery<FileSearchInput, FileSearchOutput>({
		query: "search.files",
		input: searchQueryInput!,
		fetchPage: backgroundSearch,
		resourceType: "file",
		pathScope:
			isSearchMode &&
			mode.type === "search" &&
			mode.scope === "folder" &&
			searchPath
				? searchPath
				: undefined,
		enabled:
			isSearchMode &&
			!!searchQueryInput &&
			mode.query.length >= MIN_SEARCH_LENGTH &&
			(!isLocationScope || ready || availability === "unknown") &&
			(mode.scope !== "folder" || !searchFilters.semantic || availability !== "checking"),
	});

	// Recents query
	const recentsQuery = useNormalizedQuery<FileSearchInput, FileSearchOutput>({
		query: "search.files",
		input: recentsQueryInput!,
		resourceType: "file",
		enabled: isRecentsMode && !!recentsQueryInput,
	});

	// Filtered query (pre-applied SearchFilters)
	const filteredQuery = useNormalizedQuery<FileSearchInput, FileSearchOutput>(
		{
			query: "search.files",
			input: filteredQueryInput!,
			resourceType: "file",
			refetchOnResourceChange:
				isFilteredMode &&
				mode.type === "filtered" &&
				// Whether a file belongs here depends on other files too, such as its copies.
				(mode.filters.favorite === true || !!mode.filters.redundancy || !!mode.filters.volumes),
			enabled: isFilteredMode && !!filteredQueryInput,
		},
	);

	// Tag query — fetches files tagged with a specific tag
	const tagQueryInput = useMemo(() => {
		if (!isTagMode || mode.type !== "tag") return null;
		return {
			tag_id: mode.tagId,
			include_children: false,
			min_confidence: 0.0,
		};
	}, [isTagMode, mode]);

	const tagQuery = useNormalizedQuery({
		query: "files.by_tag",
		input: tagQueryInput!,
		resourceType: "file",
		enabled: isTagMode && !!tagQueryInput,
	});

	// Directory query
	const directoryQuery = useNormalizedQuery({
		query: "files.directory_listing",
		refetchOnResourceChange: true,
		input: currentPath
			? {
					path: currentPath,
					limit: null,
					include_hidden: viewSettings.showHiddenFiles,
					sort_by: sortBy as DirectorySortBy,
					folders_first: viewSettings.foldersFirst,
					sort_direction: sortDirection,
				}
			: null!,
		resourceType: "file",
		enabled:
			!!currentPath &&
			!isVirtualView &&
			!isSearchMode &&
			!isRecentsMode &&
			!isFilteredMode &&
			!isTagMode,
		pathScope: currentPath ?? undefined,
		// First visit to a non-indexed folder returns an empty listing while
		// the ephemeral indexer warms up; poll briefly until rows appear.
		// Capped so a folder that is really empty is not polled forever.
		refetchInterval: (query) =>
			query.state.data &&
			query.state.data.files.length === 0 &&
			query.state.dataUpdateCount < 8
				? 750
				: false,
	});
	const directorySizePath =
		currentPath && "Physical" in currentPath ? currentPath : null;
	const directorySizesQuery = useLibraryQuery(
		{
			type: "files.directory_sizes",
			input: { path: directorySizePath! },
		},
		{
			enabled:
				viewSettings.calculateFolderSizes &&
				!!directorySizePath &&
				!isVirtualView &&
				!isSearchMode &&
				!isRecentsMode &&
				!isFilteredMode &&
				!isTagMode,
			// A newer request supersedes this one on the daemon; retrying would
			// make two Explorer tabs cancel each other in a loop.
			retry: false,
			staleTime: 60_000,
		},
	);
	// Re-measure when the listing changes (files created, deleted, moved).
	const directoryUpdatedAt = directoryQuery.dataUpdatedAt;
	const sizesUpdatedAt = directorySizesQuery.dataUpdatedAt;
	const refetchDirectorySizes = directorySizesQuery.refetch;
	useEffect(() => {
		if (sizesUpdatedAt > 0 && directoryUpdatedAt > sizesUpdatedAt) {
			void refetchDirectorySizes();
		}
	}, [directoryUpdatedAt, sizesUpdatedAt, refetchDirectorySizes]);

	const vcsStatusQuery = useLibraryQuery(
		{
			type: "files.vcs_status",
			input: { path: directorySizePath! },
		},
		{
			enabled:
				!!directorySizePath &&
				!isVirtualView &&
				!isSearchMode &&
				!isRecentsMode &&
				!isFilteredMode &&
				!isTagMode,
			retry: false,
			staleTime: 5_000,
		},
	);
	// Edits, new files and deletions change the Git state as well as the listing.
	const vcsUpdatedAt = vcsStatusQuery.dataUpdatedAt;
	const refetchVcsStatus = vcsStatusQuery.refetch;
	useEffect(() => {
		if (vcsUpdatedAt > 0 && directoryUpdatedAt > vcsUpdatedAt) {
			void refetchVcsStatus();
		}
	}, [directoryUpdatedAt, vcsUpdatedAt, refetchVcsStatus]);

	// Priority: filtered > tag > recents > search > virtual > directory
	const source: FileSource = isFilteredMode
		? "filtered"
		: isTagMode
			? "tag"
			: isRecentsMode
				? "recents"
				: isSearchMode
					? "search"
					: isVirtualView
						? "virtual"
						: "directory";

	const listedFiles = useMemo(() => {
		if (isFilteredMode) {
			return (
				(filteredQuery.data as FileSearchOutput | undefined)?.files ||
				[]
			);
		}
		if (isTagMode) {
			return (
				(tagQuery.data as { files: File[] } | undefined)?.files ?? []
			);
		}
		if (isRecentsMode) {
			return (recentsQuery.data as FileSearchOutput | undefined)?.files.slice(0, RECENTS_PAGE_SIZE) ?? [];
		}
		if (isSearchMode) {
			return (
				(searchQuery.data as FileSearchOutput | undefined)?.files.slice(
					0,
					SEARCH_PAGE_SIZE,
				) ?? []
			);
		}
		if (isVirtualView) {
			return virtualFiles || [];
		}
		return (
			(directoryQuery.data as { files: File[] } | undefined)?.files ?? []
		);
	}, [
		isFilteredMode,
		isTagMode,
		isRecentsMode,
		isSearchMode,
		isVirtualView,
		filteredQuery.data,
		tagQuery.data,
		recentsQuery.data,
		searchQuery.data,
		virtualFiles,
		directoryQuery.data,
	]);
	const files = useMemo(
		() =>
			source === "directory"
				? withDirectorySizes(listedFiles, directorySizesQuery.data?.sizes)
				: listedFiles,
		[source, directorySizesQuery.data, listedFiles],
	);

	const isLoading = isFilteredMode
		? filteredQuery.isLoading
		: isTagMode
			? tagQuery.isLoading
			: isRecentsMode
				? recentsQuery.isLoading
				: isSearchMode
					? searchQuery.isLoading
					: isVirtualView
						? false
						: directoryQuery.isLoading;

	const activeQuery = isFilteredMode
		? filteredQuery
		: isTagMode
			? tagQuery
			: isRecentsMode
				? recentsQuery
				: isSearchMode
					? searchQuery
					: isVirtualView
						? null
						: directoryQuery;
	const error = useStickyError(
		activeQuery,
		`${source}:${JSON.stringify(currentPath ?? null)}:${searchParams.toString()}:${JSON.stringify(searchQueryInput)}`,
	);

	const searchOutput = isSearchMode
		? (searchQuery.data as FileSearchOutput | undefined)
		: undefined;
	const filteredOutput = isFilteredMode
		? (filteredQuery.data as FileSearchOutput | undefined)
		: undefined;

	return {
		files,
		isLoading,
		error,
		source,
		searchPending: isSearchMode && searchQuery.isFetching,
		totalFound: filteredOutput
			? Number(filteredOutput.total_found)
			: searchOutput && !searchQuery.isFetching
				? Number(searchOutput.total_found)
				: undefined,
		facets: searchQuery.isFetching ? undefined : searchOutput?.facets,
		vcsStatus:
			source === "directory"
				? (vcsStatusQuery.data as VcsStatusOutput | undefined)
				: undefined,
		hasMore: isRecentsMode
			? ((recentsQuery.data as FileSearchOutput | undefined)?.files.length ?? 0) > RECENTS_PAGE_SIZE
			: isSearchMode
				? ((searchQuery.data as FileSearchOutput | undefined)?.files.length ?? 0) > SEARCH_PAGE_SIZE
				: Number(filteredOutput?.total_found ?? 0) > (searchPage + 1) * FILTERED_PAGE_SIZE,
		page: isRecentsMode ? recentsPage : isSearchMode || isFilteredMode ? searchPage : undefined,
		searchScopeFallback:
			isSearchMode && mode.type === "search"
				? (mode.scope === "folder" && !searchPath) ||
					(mode.scope === "location" && (ready || availability === "unknown") && !locationRoot)
				: false,
	};
}
