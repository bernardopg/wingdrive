import { ArrowLeft, ArrowRight, FolderOpen, Bookmarks, Info, SquareSplitHorizontal, Tag as TagIcon, TerminalWindow } from '@phosphor-icons/react';
import { useQueryClient } from '@tanstack/react-query';
import { CircleButton, CircleButtonGroup } from '@wingdrive/primitives';
import type { SearchWorkspace, SearchWorkspaceRevision } from '@wingdrive/ts-client';
import clsx from 'clsx';
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useNavigate } from 'react-router';
import { useTabManager } from '../../components/TabManager';
import {usePane} from '../../components/TabManager/PaneContext';
import { useWingDriveClient } from '../../contexts/WingDriveContext';
import { useTranslation } from '../../i18n';
import { TopBarItem, TopBarPortal } from '../../TopBar';
import { ExpandableSearchButton } from './components/ExpandableSearchButton';
import { ExplorerStatusBar } from './components/ExplorerStatusBar';
import { FolderFilterBar } from './components/FolderFilterBar';
import { PathBar } from './components/PathBar';
import { VirtualPathBar } from './components/VirtualPathBar';
import { useExplorer, type ViewMode } from './context';
import { MIN_SEARCH_LENGTH, parseSearch, SEARCH_DEBOUNCE_MS } from './hooks/searchQuery';
import { remember } from './hooks/searchWorkspace';
import { useExplorerFiles } from './hooks/useExplorerFiles';
import { useExternalFileDrop } from './hooks/useExternalFileDrop';
import { useSearchAvailability } from './hooks/useSearchAvailability';
import { useTerminalPanel } from './hooks/useTerminalPanel';
import { useVirtualListing } from './hooks/useVirtualListing';
import { MirrorPanel } from './MirrorPanel';
import { SearchLibrary } from './SearchLibrary';
import { SearchToolbar } from './SearchToolbar';
import { SortMenu, SortMenuPanel } from './SortMenu';
import { closeDockedTerminalsExcept } from './terminal/dockedTerminals';
import { localFolder } from './terminal/terminalFolder';
import { ViewModeMenu, ViewModeMenuPanel } from './ViewModeMenu';
import { ColumnView } from './views/ColumnView';
import { EmptyView } from './views/EmptyView';
import { GridView } from './views/GridView';
import { KnowledgeView } from './views/KnowledgeView';
import { ListView } from './views/ListView';
import { MediaView } from './views/MediaView';
import { SearchView } from './views/SearchView';
import { SizeView } from './views/SizeView';
import { ViewSettings, ViewSettingsPanel } from './ViewSettings';


// xterm.js loads only when a terminal opens.
const TerminalPanel = lazy(() => import('./terminal/TerminalPanel'));

interface ExplorerViewProps {
	/** The page is a search over the library: there is no folder to return to when the search is cleared. */
	searchPage?: boolean;
}

export function ExplorerView({searchPage = false}: ExplorerViewProps) {
	const {t} = useTranslation('explorer');
	const {
		inspectorVisible,
		setInspectorVisible,
		tagModeActive,
		setTagModeActive,
		viewMode,
		setViewMode,
		sortBy,
		setSortBy,
		sortDirection,
		viewSettings,
		setViewSettings,
		goBack,
		goForward,
		canGoBack,
		canGoForward,
		currentPath,
		currentView,
		navigateToPath,
		devices,
		quickPreviewFileId,
		mode,
		enterSearchMode,
		exitSearchMode,
		currentFiles,
		columnStack,
		operationalPath,
		setFolderFilter,
		searchFilters,
		setSearchPage,
 unfilteredFileCount,
		listedFiles
	} = useExplorer();

	const {isVirtualView} = useVirtualListing();
	const {
		error: listingError,
		isLoading: listingLoading,
		hasMore,
		page = 0,
		totalFound
	} = useExplorerFiles();
	// A slow listing (a cloud folder) must not look like an empty folder.
	const showListingLoading =
		listingLoading &&
		mode.type === 'browse' &&
		listedFiles.length === 0 &&
		(viewMode === 'grid' || viewMode === 'list');
	const queryClient = useQueryClient();
	const routerNavigate = useNavigate();
	const isPreviewActive = !!quickPreviewFileId;

	// Column view operates on its deepest visible folder rather than the root.
	const pathBarPath = useMemo(() => {
		if (viewMode === 'column' && columnStack.length > 1) {
			return columnStack[columnStack.length - 1];
		}
		return currentPath;
	}, [viewMode, columnStack, currentPath]);
	// Drops land where New Folder and Paste write, never in a view without a folder.


	const terminal = useTerminalPanel();
	const localSlug = useMemo(
		() => [...devices.values()].find((device) => device.is_current)?.slug,
		[devices]
	);
	// The shell follows the folder New Folder writes into; other views leave it where it is.
	useExternalFileDrop(operationalPath, localSlug);
	const terminalFolder = localFolder(operationalPath, localSlug);
	// `cd` typed in the shell takes the Explorer along.
	const followShell = useCallback(
		(path: string) => navigateToPath({Physical: {device_slug: localSlug ?? 'local', path}}),
		[navigateToPath, localSlug]
	);
	// Closing a tab hangs up its shell.
	const {tabs, split, toggleSplit} = useTabManager();
	const pane = usePane();
	const tabIds = tabs.map((tab) => tab.id).join('\n');
	useEffect(() => {
		closeDockedTerminalsExcept(tabIds.split('\n'));
	}, [tabIds]);

	const [mirrorOpen,setMirrorOpen]=useState(false);
	const openMirrors = () => {
		setToolsOpen(false);
		setMirrorOpen(true);
	};
	const openTools = () => {
		setMirrorOpen(false);
		setToolsOpen(true);
	};
	const [toolsOpen,setToolsOpen]=useState(false);
	const [historyError,setHistoryError]=useState(false);
	const [searchValue, setSearchValue] = useState('');
	const [searchOpen, setSearchOpen] = useState(false);
	const client = useWingDriveClient();
	const {availability} = useSearchAvailability(currentPath, searchOpen);
	const searchContext = JSON.stringify(currentPath);

	// One pending search at a time: each keystroke replaces the timer, so a
	// slow earlier query can never land after a newer one.
	const searchTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
	const handleSearchChange = useCallback(
		(value: string) => {
			setSearchValue(value);
			if (searchTimerRef.current) clearTimeout(searchTimerRef.current);
			searchTimerRef.current = null;

			if (value.length >= MIN_SEARCH_LENGTH) {
				if (mode.type === 'search') enterSearchMode('');
				searchTimerRef.current = setTimeout(() => {
					searchTimerRef.current = null;
					enterSearchMode(value);
				}, SEARCH_DEBOUNCE_MS);
			} else if (searchPage) {
				enterSearchMode('');
			} else if (mode.type === 'search') {
				exitSearchMode();
			}
		},
		[enterSearchMode, exitSearchMode, mode.type, searchPage]
	);

	async function commitHistory() {
		const id = client.getCurrentLibraryId();
		if (
			!id ||
			searchValue.trim().length < MIN_SEARCH_LENGTH ||
			'error' in parseSearch(searchValue, searchFilters)
		)
			return;
		try {
			const state = await client.execute<null, SearchWorkspace>(
				'query:search.workspace',
				null,
				id
			);
			if (
				state.library_id !== id ||
				!state.history_limit ||
				client.getCurrentLibraryId() !== id
			)
				return;
			const updated = remember(state, searchValue);
			await client.execute<SearchWorkspace, SearchWorkspaceRevision>(
				'action:search.save_workspace.input',
				updated,
				id
			);
			void queryClient.invalidateQueries({
				queryKey: ['search.workspace', id]
			});
		} catch {
			if (client.getCurrentLibraryId() === id) setHistoryError(true);
		}
	}

	const handleSearchClear = useCallback(() => {
		setToolsOpen(false);
		setHistoryError(false);
		if (searchTimerRef.current) clearTimeout(searchTimerRef.current);
		searchTimerRef.current = null;
		setSearchValue('');
		exitSearchMode();
		if (searchPage) enterSearchMode('', 'library');
	}, [enterSearchMode, exitSearchMode, searchPage]);

	useEffect(() => {
		client.on('library-changed', handleSearchClear);
		return () => client.off('library-changed', handleSearchClear);
	}, [client, handleSearchClear]);

	useEffect(() => {
		if (searchTimerRef.current) {
			clearTimeout(searchTimerRef.current);
			searchTimerRef.current = null;
			setSearchValue('');
		}
		return () => {
			if (searchTimerRef.current) clearTimeout(searchTimerRef.current);
		};
	}, [searchContext]);

	useEffect(() => {
		if (mode.type !== 'search') {
			setSearchValue('');
		}
	}, [mode.type]);

	// When leaving column view, navigate to the deepest column so the
	// new view shows the directory the user was actually looking at.
	const handleViewModeChange = useCallback(
		(newMode: string) => {
			if (
				viewMode === 'column' &&
				newMode !== 'column' &&
				columnStack.length > 1
			) {
				navigateToPath(columnStack[columnStack.length - 1]);
			}
			// Size and knowledge views have no filter bar; never leave a filter hiding items there.
			if (newMode === 'size' || newMode === 'knowledge') setFolderFilter(null);
			setViewMode(newMode as ViewMode);
		},
		[viewMode, columnStack, navigateToPath, setViewMode, setFolderFilter]
	);

	// Memoize submenu content to prevent infinite re-renders
	const viewModeSubmenu = useMemo(
		() => (
			<ViewModeMenuPanel
				viewMode={viewMode}
				onViewModeChange={handleViewModeChange}
			/>
		),
		[viewMode, handleViewModeChange]
	);

	const viewSettingsSubmenu = useMemo(
		() => (
			<ViewSettingsPanel
				viewSettings={viewSettings}
				setViewSettings={setViewSettings}
				viewMode={viewMode}
				totalFileCount={currentFiles.length}
			/>
		),
		[viewSettings, setViewSettings, viewMode, currentFiles.length]
	);

	const sortSubmenu = useMemo(
		() => (
			<SortMenuPanel
				sortBy={sortBy}
				sortDirection={sortDirection}
				onSortChange={setSortBy}
				viewMode={viewMode as any}
			/>
		),
		[sortBy, sortDirection, setSortBy, viewMode]
	);

	// Allow rendering if we have a currentPath, a virtual view, or a special mode
	// (tag/recents/filtered). Only the plain "browse" mode without a path is empty.
	if (!currentPath && !isVirtualView && mode.type === 'browse') {
		return <EmptyView />;
	}

	return (
		<>
			{!isPreviewActive && (
				<TopBarPortal
					left={
						<>
							<TopBarItem
								id="navigation"
								label={t('topBar.navigation')}
								priority="high"
							>
								<CircleButtonGroup>
									<CircleButton
										icon={ArrowLeft}
										onClick={goBack}
										disabled={!canGoBack}
										title={t('topBar.back')}
									/>
									<CircleButton
										icon={ArrowRight}
										onClick={goForward}
										disabled={!canGoForward}
										title={t('topBar.forward')}
									/>
								</CircleButtonGroup>
							</TopBarItem>
							{pathBarPath && (
								<TopBarItem
									id="path-bar"
									label={t('topBar.path')}
									priority="high"
								>
									<PathBar
										path={pathBarPath}
										devices={devices}
										onNavigate={navigateToPath}
									/>
								</TopBarItem>
							)}
							{currentView && (
								<TopBarItem
									id="virtual-path-bar"
									label={t('topBar.path')}
									priority="high"
								>
									<VirtualPathBar
										view={currentView}
										devices={devices}
									/>
								</TopBarItem>
							)}
						</>
					}
					right={
						<>
							<TopBarItem
								id="folder-mirrors"
								label={t('mirror.title')}
								priority="normal"
								onClick={openMirrors}
							>
								<CircleButton icon={FolderOpen} active={mirrorOpen} title={t('mirror.title')} onClick={openMirrors} />
							</TopBarItem>
							<TopBarItem
								id="search-library"
								label={t('search.libraryTools.title')}
								priority="normal"
								onClick={openTools}
							>
								<CircleButton icon={Bookmarks} active={toolsOpen} title={t('search.libraryTools.title')} onClick={openTools} />
							</TopBarItem>
							<TopBarItem
								id="search"
								label={t('topBar.search')}
								priority="high"
							>
								<div className="flex items-center gap-1">
									<ExpandableSearchButton
										defaultExpanded={searchPage}
										onSubmit={() => void commitHistory()}
										onExpandedChange={setSearchOpen}
										placeholder={
											currentPath
												? t(
														'search.inCurrentFolderPlaceholder'
													)
												: t('search.placeholder')
										}
										value={searchValue}
										onChange={handleSearchChange}
										onClear={handleSearchClear}
									/>
								</div>
							</TopBarItem>
							<TopBarItem
								id="tag-mode"
								label={t('topBar.tags')}
								priority="low"
								onClick={() => setTagModeActive(!tagModeActive)}
							>
								<CircleButton
									icon={TagIcon}
									onClick={() =>
										setTagModeActive(!tagModeActive)
									}
									active={tagModeActive}
									title={t('topBar.tagMode')}
								/>
							</TopBarItem>
							<TopBarItem
								id="view-mode"
								label={t('viewMode.title')}
								priority="normal"
								submenuContent={viewModeSubmenu}
							>
								<ViewModeMenu
									viewMode={viewMode}
									onViewModeChange={handleViewModeChange}
								/>
							</TopBarItem>
							<TopBarItem
								id="view-settings"
								label={t('viewSettings.title')}
								priority="low"
								submenuContent={viewSettingsSubmenu}
							>
								<ViewSettings
									totalFileCount={currentFiles.length}
								/>
							</TopBarItem>
							<TopBarItem
								id="sort"
								label={t('sort.title')}
								priority="low"
								submenuContent={sortSubmenu}
							>
								<SortMenu
									sortBy={sortBy}
									sortDirection={sortDirection}
									onSortChange={setSortBy}
									viewMode={viewMode as any}
								/>
							</TopBarItem>
							{terminal.supported && (
								<TopBarItem
									id="terminal-toggle"
									label={t(
										terminal.visible
											? 'contextMenu.hideTerminalPanel'
											: 'contextMenu.showTerminalPanel'
									)}
									priority="normal"
									onClick={terminal.toggle}
								>
									<CircleButton
										icon={TerminalWindow}
										onClick={terminal.toggle}
										active={terminal.visible}
										title={t(
											terminal.visible
												? 'contextMenu.hideTerminalPanel'
												: 'contextMenu.showTerminalPanel'
										)}
									/>
								</TopBarItem>
							)}
							<TopBarItem
								id="split-view"
								label={t('topBar.splitView')}
								priority="low"
								onClick={toggleSplit}
							>
								<CircleButton
									icon={SquareSplitHorizontal}
									onClick={toggleSplit}
									active={!!split}
									title={t('topBar.splitView')}
								/>
							</TopBarItem>
							{/* The split view shows the Inspector in its second pane. */}
							{!(pane.split && pane.pane === 'primary') && (
								<TopBarItem
									id="inspector-toggle"
									label={t('topBar.inspector')}
									priority="normal"
									onClick={() =>
										setInspectorVisible(!inspectorVisible)
									}
								>
									<CircleButton
										icon={Info}
										onClick={() =>
											setInspectorVisible(!inspectorVisible)
										}
										active={!inspectorVisible}
										title={t('topBar.inspector')}
									/>
								</TopBarItem>
							)}
						</>
					}
				/>
			)}

			<div
				className={clsx(
					'relative flex h-full w-full flex-col overflow-hidden pt-1.5',
					viewMode === 'size' ? 'bg-transparent' : 'bg-app/80'
				)}
			>
				{historyError && (
					<p role="alert">{t('search.libraryTools.writeError')}</p>
				)}
				{mirrorOpen && <MirrorPanel key={client.getCurrentLibraryId()} folder={terminalFolder ?? undefined} close={()=>setMirrorOpen(false)}/> }
				{toolsOpen && (
					<SearchLibrary
						onClose={() => setToolsOpen(false)}
						onRestore={(text) => {
							if (searchTimerRef.current)
								clearTimeout(searchTimerRef.current);
							searchTimerRef.current = null;
							setSearchValue(text);
						}}
					/>
				)}
				{searchOpen && mode.type === 'browse' && (
					<div
						role="status"
						className="text-sidebar-ink-dull px-3 py-1 text-xs"
					>
						{t(`search.availability.${availability}`)}
					</div>
				)}
				{mode.type === 'search' && (
					<SearchToolbar onClear={handleSearchClear} />
				)}
				{/* Each listing view filters itself; size and knowledge views are visualizations. */}
				{mode.type === 'browse' &&
					viewMode !== 'size' &&
					viewMode !== 'knowledge' && (
						<FolderFilterBar
							shown={listedFiles.length}
							total={unfilteredFileCount ?? listedFiles.length}
						/>
					)}
				<div
					// A new page starts at its top.
					key={mode.type === 'filtered' ? page : undefined}
					className={clsx(
						'flex-1',
						viewMode === 'size'
							? 'overflow-visible'
							: 'overflow-auto'
					)}
				>
					<>
						{listingError ? (
							<div
								className="flex h-full flex-col items-center justify-center gap-3 p-6"
								role="alert"
							>
								<p>
									{t('errors.couldNotOpenLocation', {
										error: listingError.message
									})}
								</p>
								<button
									onClick={() =>
										void queryClient.invalidateQueries()
									}
								>
									{t('actions.tryAgain')}
								</button>
								<button onClick={() => routerNavigate('/')}>
									{t('actions.goToOverview')}
								</button>
							</div>
						) : showListingLoading ? (
							<div
								className="text-ink-dull flex h-full items-center justify-center text-sm"
								role="status"
							>
								{t('statusBar.loading')}
							</div>
						) : mode.type === 'search' ? (
							<SearchView />
						) : viewMode === 'grid' ? (
							<GridView />
						) : viewMode === 'list' ? (
							<ListView />
						) : viewMode === 'column' ? (
							<ColumnView />
						) : viewMode === 'size' ? (
							<SizeView />
						) : viewMode === 'knowledge' ? (
							<KnowledgeView />
						) : (
							<MediaView />
						)}
					</>
				</div>
				{mode.type === 'filtered' && (page > 0 || hasMore) && (
					<nav
						aria-label={t('pagination.filePages')}
						className="text-ink flex items-center justify-center gap-3 p-2 text-sm"
					>
						<button
							type="button"
							disabled={page === 0 || listingLoading}
							onClick={() => setSearchPage(page - 1)}
						>
							{t('pagination.previous')}
						</button>
						<span>{t('pagination.page', {count: page + 1})}</span>
						{totalFound !== undefined && (
							<span className="text-ink-dull">
								{t('pagination.totalFiles', {
									count: totalFound,
									formattedCount: totalFound.toLocaleString()
								})}
							</span>
						)}
						<button
							type="button"
							disabled={!hasMore || listingLoading}
							onClick={() => setSearchPage(page + 1)}
						>
							{t('pagination.next')}
						</button>
					</nav>
				)}
				{terminal.visible && (
					<Suspense fallback={null}>
						<TerminalPanel
							tabId={terminal.tabId}
							folder={terminalFolder}
							height={terminal.height}
							onHeightChange={terminal.setHeight}
							onShellFolder={followShell}
							onExit={terminal.hide}
							onHide={terminal.toggle}
						/>
					</Suspense>
				)}
				{!listingError && viewMode !== 'size' && (
					<ExplorerStatusBar path={pathBarPath} />
				)}
			</div>
		</>
	);
}