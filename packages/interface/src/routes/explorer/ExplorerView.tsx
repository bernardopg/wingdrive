import {useWingDriveClient} from '../../contexts/WingDriveContext';
import {useSearchAvailability} from './hooks/useSearchAvailability';
import {
	ArrowLeft,
	ArrowRight,
	Info,
	SquareSplitHorizontal,
	Tag as TagIcon,
	TerminalWindow
} from '@phosphor-icons/react';
import {useQueryClient} from '@tanstack/react-query';
import {CircleButton, CircleButtonGroup} from '@wingdrive/primitives';
import clsx from 'clsx';
import {lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {useNavigate} from 'react-router';
import {useTabManager} from '../../components/TabManager';
import {TopBarItem, TopBarPortal} from '../../TopBar';
import {ExpandableSearchButton} from './components/ExpandableSearchButton';
import {ExplorerStatusBar} from './components/ExplorerStatusBar';
import {FolderFilterBar} from './components/FolderFilterBar';
import {PathBar} from './components/PathBar';
import {VirtualPathBar} from './components/VirtualPathBar';
import {useExplorer, type ViewMode} from './context';
import {useExplorerFiles} from './hooks/useExplorerFiles';
import {MIN_SEARCH_LENGTH, SEARCH_DEBOUNCE_MS} from './hooks/searchQuery';
import {useExternalFileDrop} from './hooks/useExternalFileDrop';
import {useTerminalPanel} from './hooks/useTerminalPanel';
import {useVirtualListing} from './hooks/useVirtualListing';
import {SearchToolbar} from './SearchToolbar';
import {closeDockedTerminalsExcept} from './terminal/dockedTerminals';
import {localFolder} from './terminal/terminalFolder';
import {SortMenu, SortMenuPanel} from './SortMenu';
import {ViewModeMenu, ViewModeMenuPanel} from './ViewModeMenu';
import {ColumnView} from './views/ColumnView';
import {EmptyView} from './views/EmptyView';
import {GridView} from './views/GridView';
import {KnowledgeView} from './views/KnowledgeView';
import {ListView} from './views/ListView';
import {MediaView} from './views/MediaView';
import {SearchView} from './views/SearchView';
import {SizeView} from './views/SizeView';
import {ViewSettings, ViewSettingsPanel} from './ViewSettings';
import {useTranslation} from '../../i18n';

// xterm.js loads only when a terminal opens.
const TerminalPanel = lazy(() => import('./terminal/TerminalPanel'));

export function ExplorerView() {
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
		unfilteredFileCount,
		listedFiles
	} = useExplorer();

	const {isVirtualView} = useVirtualListing();
	const {error: listingError, isLoading: listingLoading} = useExplorerFiles();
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
	useExternalFileDrop(operationalPath);

	const terminal = useTerminalPanel();
	const localSlug = useMemo(
		() => [...devices.values()].find((device) => device.is_current)?.slug,
		[devices]
	);
	// The shell follows the folder New Folder writes into; other views leave it where it is.
	const terminalFolder = localFolder(operationalPath, localSlug);
	// `cd` typed in the shell takes the Explorer along.
	const followShell = useCallback(
		(path: string) => navigateToPath({Physical: {device_slug: localSlug ?? 'local', path}}),
		[navigateToPath, localSlug]
	);
	// Closing a tab hangs up its shell.
	const {tabs, split, toggleSplit} = useTabManager();
	const tabIds = tabs.map((tab) => tab.id).join('\n');
	useEffect(() => {
		closeDockedTerminalsExcept(tabIds.split('\n'));
	}, [tabIds]);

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
			} else if (mode.type === 'search') {
				exitSearchMode();
			}
		},
		[enterSearchMode, exitSearchMode, mode.type]
	);

	const handleSearchClear = useCallback(() => {
		if (searchTimerRef.current) clearTimeout(searchTimerRef.current);
		searchTimerRef.current = null;
		setSearchValue('');
		exitSearchMode();
	}, [exitSearchMode]);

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
								id="search"
								label={t('topBar.search')}
								priority="high"
							>
								<ExpandableSearchButton
									onExpandedChange={setSearchOpen}
									placeholder={
										currentPath
											? t('search.inCurrentFolderPlaceholder')
											: t('search.placeholder')
									}
									value={searchValue}
									onChange={handleSearchChange}
									onClear={handleSearchClear}
								/>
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
									label={t(terminal.visible ? 'contextMenu.hideTerminalPanel' : 'contextMenu.showTerminalPanel')}
									priority="normal"
									onClick={terminal.toggle}
								>
									<CircleButton
										icon={TerminalWindow}
										onClick={terminal.toggle}
										active={terminal.visible}
										title={t(terminal.visible ? 'contextMenu.hideTerminalPanel' : 'contextMenu.showTerminalPanel')}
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
							<TopBarItem
								id="inspector-toggle"
								label={t('topBar.inspector')}
								priority="high"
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
				{searchOpen && mode.type === 'browse' && (
					<div role="status" className="px-3 py-1 text-xs text-sidebar-ink-dull">
						{t(`search.availability.${availability}`)}
					</div>
				)}
				{mode.type === 'search' && <SearchToolbar onClear={handleSearchClear} />}
				{/* Each listing view filters itself; size and knowledge views are visualizations. */}
				{mode.type === 'browse' && viewMode !== 'size' && viewMode !== 'knowledge' && (
					<FolderFilterBar
						shown={listedFiles.length}
						total={unfilteredFileCount ?? listedFiles.length}
					/>
				)}
				<div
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
									{t('errors.couldNotOpenLocation', {error: listingError.message})}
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
								className="flex h-full items-center justify-center text-sm text-ink-dull"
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
