import { useMemo } from "react";
import type { File } from "@wingdrive/ts-client";
import { explorerPath, type ExplorerParams } from "../explorerRoute";
import { isLibraryView, libraryViewInput } from "../fileLogic";
import { useNormalizedQuery } from "../../../client";
import { useVirtualListing } from "./useVirtualListing";

export type FileSource = "virtual" | "directory" | "search";

export interface ExplorerFilesResult {
	files: File[];
	isLoading: boolean;
	error: Error | null;
	refetch: () => void;
	source: FileSource;
}

/**
 * Centralized hook for fetching files in the mobile explorer.
 *
 * Handles two file sources with priority:
 * 1. Virtual listings (devices/volumes/locations)
 * 2. Directory listings (normal file browsing)
 */
export function useExplorerFiles(
	params: ExplorerParams | undefined,
): ExplorerFilesResult {
	// Check for virtual listing first
	const libraryView = params?.type === "view" && isLibraryView(params.view) ? params.view : null;
	const virtual = useVirtualListing(libraryView ? undefined : params);
	const { isVirtualView } = virtual;

	const currentPath = useMemo(() => explorerPath(params), [params]);

	// Directory query
	const directoryQuery = useNormalizedQuery({
		query: "files.directory_listing",
		...(currentPath && !isVirtualView ? {
			input: {
				path: currentPath,
				limit: null,
				include_hidden: false,
				sort_by: "name",
				folders_first: true,
			},
			enabled: true,
		} : { input: null, enabled: false }),
		resourceType: "file",
		pathScope: currentPath ?? undefined,
	});

	const searchQuery = useNormalizedQuery({
		query: "search.files",
		...(libraryView ? { input: libraryViewInput(libraryView), enabled: true } : { input: null, enabled: false }),
		resourceType: "file",
		refetchOnResourceChange: libraryView === "favorites",
	});

	// Determine source and files with priority: virtual > library view > directory
	const source: FileSource = isVirtualView ? "virtual" : libraryView ? "search" : "directory";

	const files = useMemo(() => {
		if (isVirtualView) {
			return virtual.files ?? [];
		}
		if (libraryView) {
			return searchQuery.data?.files || [];
		}
		return directoryQuery.data?.files ?? [];
	}, [isVirtualView, virtual.files, libraryView, searchQuery.data, directoryQuery.data]);

	const listing = isVirtualView ? virtual : libraryView ? searchQuery : directoryQuery;
	return {
		files,
		isLoading: listing.isLoading,
		error: listing.error ?? null,
		refetch: listing.refetch,
		source,
	};
}
