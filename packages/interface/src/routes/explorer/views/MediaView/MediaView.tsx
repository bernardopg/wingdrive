import { useVirtualizer } from "@tanstack/react-virtual";
import {
	useRef,
	useMemo,
	useState,
	useEffect,
	useLayoutEffect,
} from "react";
import { useLocation } from "react-router";
import { useExplorer } from "../../context";
import { useSelection } from "../../SelectionContext";
import { useNormalizedQuery } from "../../../../contexts/WingDriveContext";
import type { File } from "@wingdrive/ts-client";
import { MediaViewItem } from "./MediaViewItem";
import { DateHeader, DATE_HEADER_HEIGHT } from "./DateHeader";
import { formatDate, getItemDate, normalizeDateToMidnight } from "./utils";
import { useExplorerFiles } from "../../hooks/useExplorerFiles";
import { useFolderFilter } from "../../hooks/useFolderFilter";
import {useTabScroll} from '../../hooks/useTabScroll';
import { useKeepTopRow } from "./useKeepTopRow";
import { useTranslation } from "../../../../i18n";
import {usePaneFocusedRef} from "../../../../components/TabManager/PaneContext";

// Helper to check if a file is a media file (image or video)
function isMediaFile(file: File): boolean {
	if (!file.extension) return false;
	const ext = file.extension.toLowerCase();
	const imageExts = ['jpg', 'jpeg', 'png', 'gif', 'webp', 'heic', 'heif', 'svg', 'bmp', 'tiff'];
	const videoExts = ['mp4', 'mov', 'avi', 'mkv', 'webm', 'm4v', 'flv', 'wmv'];
	return imageExts.includes(ext) || videoExts.includes(ext);
}

/** Whether `files.media_listing` lists a file: it goes by the kind the core read, not by the extension. */
function isListedMedia(file: File): boolean {
	const kind = file.content_identity?.kind ?? file.content_kind;
	return kind === "image" || kind === "video";
}

export function MediaView() {
	const {t} = useTranslation("explorer");
	const { key: visit } = useLocation();
	const { currentPath, sortBy, setSortBy, setCurrentFiles, mode } = useExplorer();

	// Set default sort to "datetaken" when entering media view
	useEffect(() => {
		if (
			sortBy !== "datetaken" &&
			sortBy !== "modified" &&
			sortBy !== "created" &&
			sortBy !== "name" &&
			sortBy !== "size"
		) {
			setSortBy("datetaken");
		}
	}, [sortBy, setSortBy]);

	// Recents, tags, filters, search and device listings already have a file
	// collection; only a plain folder needs the recursive media listing.
	const { files: explorerFiles, source } = useExplorerFiles();
	const usesExplorerFiles = source !== "directory";

	// Recursive media listing for a plain folder
	const mediaQuery = useNormalizedQuery({
		query: "files.media_listing",
		input: currentPath
			? {
					path: currentPath,
					include_descendants: true,
					media_types: null,
					limit: 10000,
					sort_by: sortBy as any, // MediaSortBy is a subset of DirectorySortBy
				}
			: null!,
		resourceType: "file",
		pathScope: currentPath ?? undefined,
		includeDescendants: true, // Recursive - show all media in subdirectories
		enabled: !!currentPath && !usesExplorerFiles,
		resourceFilter: isListedMedia,
	});

	// The recursive listing needs an index. A folder outside every indexed
	// location fails it, so show the media of the folder listing instead,
	// which works without an index (not recursive).
	const showsFolderMedia =
		usesExplorerFiles || (mediaQuery.isError && !mediaQuery.data);

	const mediaFiles = useMemo(() => {
		if (showsFolderMedia) {
			return explorerFiles.filter(isMediaFile);
		}
		// Normal mode: use media_listing query
		return mediaQuery.data?.files ?? [];
	}, [showsFolderMedia, explorerFiles, mediaQuery.data?.files]);
	const { files, unfilteredCount } = useFolderFilter(mediaFiles);

	// Update current files in explorer context for quick preview navigation
	useEffect(() => {
		setCurrentFiles(files, unfilteredCount);
	}, [files, unfilteredCount, setCurrentFiles]);

	if (!usesExplorerFiles && mediaQuery.isLoading) {
		return (
			<div className="flex items-center justify-center h-full text-ink-dull">
				{t("general.loadingMedia")}
			</div>
		);
	}

	if (!usesExplorerFiles && !currentPath) {
		return (
			<div className="flex flex-col items-center justify-center h-full text-ink-dull gap-2">
				<div className="text-lg">{t("general.noLocationSelected")}</div>
				<div className="text-sm">
					{t("emptyState.selectLocationForMedia")}
				</div>
			</div>
		);
	}

	if (files.length === 0) {
		return (
			<div className="flex flex-col items-center justify-center h-full text-ink-dull gap-2">
				<div className="text-lg">{t("emptyState.noMediaFound")}</div>
				<div className="text-sm">
					{t(mode.type === "search"
						? "emptyState.noMatchingMedia"
						: usesExplorerFiles
							? "emptyState.noMediaInView"
							: "emptyState.noMediaInLocation")}
				</div>
			</div>
		);
	}

	// Each visit to a folder gets its own gallery, so nothing measured or scrolled in the last one is left.
	return <MediaGallery key={visit} files={files} />;
}

function MediaGallery({ files }: { files: File[] }) {
	// Keys go to the focused pane of a split view only.
	const paneFocused = usePaneFocusedRef();
	const { viewSettings, scrollPosition } = useExplorer();
	const {
		selectFile,
		focusedIndex,
		setFocusedIndex,
		setSelectedFiles,
		selectedFileIds,
	} = useSelection();
	const { gridSize } = viewSettings;
	// Fixed 1px gap for Apple Photos style
	const gapSize = 1;

	const parentRef = useRef<HTMLDivElement>(null);
	const [containerWidth, setContainerWidth] = useState(0);
	const [scrollOffset, setScrollOffset] = useState(0);

	// Track container width with ResizeObserver AND window resize
	useLayoutEffect(() => {
		const element = parentRef.current;
		if (!element) return;

		let rafId: number | null = null;

		const updateWidth = () => {
			if (rafId) return; // Debounce with requestAnimationFrame

			rafId = requestAnimationFrame(() => {
				rafId = null;
				// Without the vertical scrollbar, which takes room on Windows
				const newWidth = element.clientWidth;

				if (newWidth > 0) {
					setContainerWidth(newWidth);
				}
			});
		};

		// ResizeObserver for when the element itself resizes
		const resizeObserver = new ResizeObserver(() => {
			updateWidth();
		});

		// Window resize listener as fallback
		const handleWindowResize = () => {
			updateWidth();
		};

		resizeObserver.observe(element);
		window.addEventListener("resize", handleWindowResize);

		// Set initial width immediately
		setContainerWidth(element.clientWidth);

		return () => {
			if (rafId) cancelAnimationFrame(rafId);
			resizeObserver.disconnect();
			window.removeEventListener("resize", handleWindowResize);
		};
	}, []);

	// Track scroll position
	useEffect(() => {
		const element = parentRef.current;
		if (!element) return;

		const handleScroll = () => {
			setScrollOffset(element.scrollTop);
		};

		element.addEventListener("scroll", handleScroll, { passive: true });
		return () => {
			element.removeEventListener("scroll", handleScroll);
		};
	}, []);

	// Keyboard navigation for media view
	useEffect(() => {
		const handleKeyDown = (e: KeyboardEvent) => {
			if (!paneFocused.current) return;
			if (
				!["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(
					e.key,
				)
			) {
				return;
			}
			if (files.length === 0) return;

			e.preventDefault();

			// Calculate columns based on container width
			const itemWidth = gridSize + gapSize;
			const cols =
				containerWidth > 0
					? Math.max(4, Math.floor(containerWidth / itemWidth))
					: 8;

			let newIndex = focusedIndex;

			if (e.key === "ArrowUp") {
				newIndex = Math.max(0, focusedIndex - cols);
			} else if (e.key === "ArrowDown") {
				newIndex = Math.min(files.length - 1, focusedIndex + cols);
			} else if (e.key === "ArrowLeft") {
				newIndex = Math.max(0, focusedIndex - 1);
			} else if (e.key === "ArrowRight") {
				newIndex = Math.min(files.length - 1, focusedIndex + 1);
			}

			if (newIndex !== focusedIndex && files[newIndex]) {
				setFocusedIndex(newIndex);
				setSelectedFiles([files[newIndex]]);

				// Scroll selected item into view
				const element = document.querySelector(
					`[data-file-id="${files[newIndex].id}"]`,
				);
				if (element) {
					element.scrollIntoView({
						block: "nearest",
						behavior: "smooth",
					});
				}
			}
		};

		window.addEventListener("keydown", handleKeyDown);
		return () => window.removeEventListener("keydown", handleKeyDown);
	}, [
		files,
		focusedIndex,
		gridSize,
		gapSize,
		containerWidth,
		setFocusedIndex,
		setSelectedFiles,
	]);

	// Calculate columns and actual item size to fill available space
	const { columns, actualItemSize } = useMemo(() => {
		if (!containerWidth) return { columns: 8, actualItemSize: gridSize };
		const itemWidth = gridSize + gapSize;
		const cols = Math.max(4, Math.floor(containerWidth / itemWidth));
		// Calculate actual size to perfectly fill the width
		const totalGapWidth = (cols - 1) * gapSize;
		const availableWidth = containerWidth - totalGapWidth;
		const itemSize = Math.floor(availableWidth / cols);
		return { columns: cols, actualItemSize: itemSize };
	}, [containerWidth, gridSize, gapSize]);

	// Calculate row count
	const rowCount = Math.ceil(files.length / columns);

	// Calculate overscan based on viewport height (3 pages worth for smoother scrolling)
	const overscanCount = useMemo(() => {
		if (!parentRef.current) return 10;
		const viewportHeight = parentRef.current.clientHeight;
		const rowHeight = actualItemSize + gapSize;
		const rowsPerPage = Math.ceil(viewportHeight / rowHeight);
		// 3 pages in each direction to reduce flickering
		return Math.max(10, rowsPerPage * 3);
	}, [actualItemSize, gapSize, containerWidth]);

	// Row virtualizer for vertical scrolling
	const rowVirtualizer = useVirtualizer({
		count: rowCount,
		initialOffset: scrollPosition.top,
		getScrollElement: () => parentRef.current,
		estimateSize: () => actualItemSize + gapSize,
		overscan: overscanCount,
	});

	// The virtualizer caches row heights and does not see a new estimateSize. The tile size follows
	// the width even while the column count stays the same, so it has to be here too.
	useLayoutEffect(() => {
		rowVirtualizer.measure();
	}, [columns, actualItemSize, rowCount, rowVirtualizer]);

	const rowHeight = actualItemSize + gapSize;
	// The element has the height of all rows, so it can scroll to any of them.
	const laidOut =
		containerWidth > 0 &&
		rowVirtualizer.getTotalSize() === rowCount * rowHeight;
	useTabScroll(parentRef, laidOut);
	useKeepTopRow(
		parentRef,
		{ columns, rowHeight, offset: DATE_HEADER_HEIGHT },
		laidOut,
	);

	const virtualRows = rowVirtualizer.getVirtualItems();

	// Calculate date range for visible items
	const dateRange = useMemo(() => {
		if (files.length === 0 || virtualRows.length === 0) return undefined;

		const viewportHeight = parentRef.current?.clientHeight ?? 0;

		// Find first and last visible rows
		let firstRowIndex: number | undefined;
		let lastRowIndex: number | undefined;

		for (let i = 0; i < virtualRows.length; i++) {
			const row = virtualRows[i];
			if (row.end >= scrollOffset) {
				firstRowIndex = row.index;
				break;
			}
		}

		for (let i = virtualRows.length - 1; i >= 0; i--) {
			const row = virtualRows[i];
			if (row.start <= scrollOffset + viewportHeight) {
				lastRowIndex = row.index;
				break;
			}
		}

		if (firstRowIndex === undefined || lastRowIndex === undefined)
			return undefined;

		// Convert row indices to item indices
		let firstItemIndex = firstRowIndex * columns;
		let lastItemIndex = Math.min(
			lastRowIndex * columns + columns,
			files.length - 1,
		);

		// Find first valid date
		let firstDate: Date | undefined;
		for (let i = firstItemIndex; i <= lastItemIndex; i++) {
			const file = files[i];
			if (file) {
				const dateStr = getItemDate(file);
				if (dateStr) {
					firstDate = normalizeDateToMidnight(dateStr);
					break;
				}
			}
		}

		// Find last valid date
		let lastDate: Date | undefined;
		for (let i = lastItemIndex; i >= firstItemIndex; i--) {
			const file = files[i];
			if (file) {
				const dateStr = getItemDate(file);
				if (dateStr) {
					lastDate = normalizeDateToMidnight(dateStr);
					break;
				}
			}
		}

		if (!firstDate && !lastDate) return undefined;
		if (firstDate && !lastDate) return formatDate(firstDate);
		if (!firstDate && lastDate) return formatDate(lastDate);

		if (firstDate && lastDate) {
			if (firstDate.getTime() === lastDate.getTime()) {
				return formatDate(firstDate);
			}
			return formatDate({ from: firstDate, to: lastDate });
		}

		return undefined;
	}, [files, virtualRows, columns, scrollOffset, parentRef]);

	return (
		<div
			ref={parentRef}
			// The gutter stays without a scrollbar. If it did not, a gallery that only fits beside
			// a scrollbar would add and remove it forever, because the tiles follow the width.
			// They follow it one frame late, when a narrower window would flash a horizontal scrollbar.
			className="absolute inset-0 overflow-x-hidden overflow-y-auto [scrollbar-gutter:stable]"
			style={{
				contain: "strict",
			}}
		>
			{/* Sticky date header in top-left corner */}
			<div className="sticky top-3 left-3 z-20 pointer-events-none">
				<DateHeader date={dateRange} />
			</div>

			<div
				className="relative w-full"
				style={{
					height: `${rowVirtualizer.getTotalSize()}px`,
					willChange: "contents",
				}}
			>
				{virtualRows.map((virtualRow) => {
					// Calculate items in this row
					const startIndex = virtualRow.index * columns;
					const endIndex = Math.min(
						startIndex + columns,
						files.length,
					);
					const rowTop = virtualRow.start;

					// Render items directly without intermediate array
					return Array.from(
						{ length: endIndex - startIndex },
						(_, idx) => {
							const i = startIndex + idx;
							const file = files[i];
							if (!file) return null;

							const columnIndex = i % columns;
							const left =
								columnIndex * (actualItemSize + gapSize);

							return (
								<div
									key={file.id}
									tabIndex={-1}
									className="absolute outline-none focus:outline-none"
									style={{
										top: `${rowTop}px`,
										left: `${left}px`,
										width: `${actualItemSize}px`,
										height: `${actualItemSize}px`,
									}}
								>
									<MediaViewItem
										file={file}
										allFiles={files}
										selected={selectedFileIds.has(file.id)}
										focused={i === focusedIndex}
										onSelect={selectFile}
										size={actualItemSize}
									/>
								</div>
							);
						},
					);
				})}
			</div>
		</div>
	);
}
