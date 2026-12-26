import {
	ArrowsInLineVertical,
	ArrowsOutLineVertical,
	CaretRight,
	Folder,
	FolderOpen,
	HardDrives,
	House
} from '@phosphor-icons/react';
import type {Icon} from '@phosphor-icons/react';
import {useQuery} from '@tanstack/react-query';
import type {File, WingPath} from '@wingdrive/ts-client';
import {useNormalizedQuery, useSidebarStore} from '@wingdrive/ts-client';
import clsx from 'clsx';
import {useCallback, useEffect, useRef, useState} from 'react';
import {useSearchParams} from 'react-router';
import {useSidebarNavigate} from '../../TabManager/useSidebarNavigate';

import {usePlatform} from '../../../contexts/PlatformContext';
import {useTranslation} from '../../../i18n';
import {useExplorer} from '../../../routes/explorer/context';
import {useOpenInNewTabAction} from '../../../routes/explorer/OpenFileProvider';
import {wingPathFromParam} from '../../../routes/explorer/wingPathParam';
import {explorerUrlForDirectory} from '../../TabManager/LaunchRequestSync';
import {GroupHeader} from '../GroupHeader';
import {ancestorsWithin, isWithin, normalizeFolder, rootFor} from './folderTreePaths';

/** Sidebar collapse key; the section is not a wing group stored by the daemon. */
const SECTION_ID = 'folder-tree';
/** Indentation per tree level, in pixels. */
const INDENT = 12;
/**
 * Most folders one "expand" click opens. Each one lists its directory, and
 * the levels below a home folder or the filesystem root hold thousands.
 */
const EXPAND_BATCH = 50;
/** Polls while a folder the indexer has not seen yet still lists empty. */
const WARMUP_POLLS = 6;
/**
 * Reads again while the folder the active tab shows is missing from its parent. The daemon handles
 * file system events in order, so a folder made after thousands of other changes arrives late: 5 s
 * after 10,000 deletions, more on a slow machine. The wait grows by half a second per read, up to 5 s,
 * and the reads stop after about a minute.
 */
const MISSING_POLL_MS = 1_000;
const MISSING_POLL_STEP_MS = 500;
const MISSING_POLL_MAX_MS = 5_000;
const MISSING_POLLS = 16;

interface Root {
	path: string;
	label: string;
	icon: Icon;
}

/** The physical folder the active tab shows, from the Explorer URL. */
function useCurrentFolder(): string | null {
	const [params] = useSearchParams();
	const raw = params.get('path');
	const path = raw ? wingPathFromParam(raw) : null;
	return path && 'Physical' in path ? normalizeFolder(path.Physical.path) : null;
}

/**
 * Collapsible folder tree rooted at the home folder and the filesystem root,
 * as the Folders panel of Dolphin and the tree of Windows Explorer. Platforms
 * that cannot tell the home folder (the web UI) show the root alone. It opens
 * the branch of the folder the active tab shows and highlights it.
 */
export function FolderTree({sortableAttributes, sortableListeners}: {
	sortableAttributes?: React.HTMLAttributes<HTMLElement>;
	sortableListeners?: React.DOMAttributes<HTMLElement>;
} = {}) {
	const {t} = useTranslation('navigation');
	const platform = usePlatform();
	const {collapsedGroups, toggleGroup} = useSidebarStore();
	const isCollapsed = collapsedGroups.has(SECTION_ID);
	const current = useCurrentFolder();
	const [expanded, setExpanded] = useState<Set<string>>(() => new Set());

	const {data: home} = useQuery({
		queryKey: ['platform', 'homeDir'],
		queryFn: () => platform.homeDir!(),
		enabled: !!platform.homeDir,
		staleTime: Infinity
	});

	const roots: Root[] = [
		...(home ? [{path: normalizeFolder(home), label: t('folderTree.home'), icon: House}] : []),
		{path: '/', label: t('folderTree.computer'), icon: HardDrives}
	];
	const rootPaths = roots.map((root) => root.path);

	// Follow navigation: open every folder above the current one, once per change.
	const followRoot = current ? rootFor(current, rootPaths) : null;
	useEffect(() => {
		if (!current || !followRoot) return;
		const ancestors = ancestorsWithin(current, followRoot);
		if (ancestors.length === 0) return;
		setExpanded((previous) => {
			if (ancestors.every((path) => previous.has(path))) return previous;
			return new Set([...previous, ...ancestors]);
		});
	}, [current, followRoot]);

	const toggle = (path: string) =>
		setExpanded((previous) => {
			const next = new Set(previous);
			if (next.has(path)) next.delete(path);
			else next.add(path);
			return next;
		});

	// Folders on screen that may hold subfolders. Each click opens the
	// shallowest closed ones, capped at EXPAND_BATCH: a recursive
	// expand of the filesystem root would list every folder on the disk.
	// Counted, not a set: the home folder shows both as a root and under
	// Computer, and closing one copy must not forget the other.
	const visible = useRef(new Map<string, number>());
	const registerVisible = useCallback((path: string) => {
		const counts = visible.current;
		counts.set(path, (counts.get(path) ?? 0) + 1);
		return () => {
			const left = (counts.get(path) ?? 1) - 1;
			if (left > 0) counts.set(path, left);
			else counts.delete(path);
		};
	}, []);
	const expandVisible = () =>
		setExpanded((previous) => {
			const depth = (path: string) => path.split('/').length;
			const closed = [...visible.current.keys()]
				.filter((path) => !previous.has(path))
				.sort((a, b) => depth(a) - depth(b) || a.localeCompare(b));
			return new Set([...previous, ...closed.slice(0, EXPAND_BATCH)]);
		});
	const collapseAll = () => setExpanded(new Set());

	return (
		<div>
			<GroupHeader
				sortableAttributes={sortableAttributes}
				sortableListeners={sortableListeners}
				label={t('folderTree.title')}
				isCollapsed={isCollapsed}
				onToggle={() => toggleGroup(SECTION_ID)}
				actions={
					!isCollapsed && (
						<div className="flex items-center">
							<TreeAction
								label={t('folderTree.expandAll')}
								icon={ArrowsOutLineVertical}
								onClick={expandVisible}
							/>
							<TreeAction
								label={t('folderTree.collapseAll')}
								icon={ArrowsInLineVertical}
								onClick={collapseAll}
							/>
						</div>
					)
				}
			/>
			{!isCollapsed && (
				<div role="tree" aria-label={t('folderTree.title')} className="space-y-0.5">
					{roots.map((root, index) => (
						<FolderNode
							key={root.path}
							path={root.path}
							label={root.label}
							icon={root.icon}
							depth={0}
							entry={index === 0}
							expanded={expanded}
							onToggle={toggle}
							registerVisible={registerVisible}
							current={current}
							// The filesystem root lists the home folder's parent too; the
							// tree only follows a folder in the deepest root holding it.
							follows={followRoot === root.path}
						/>
					))}
				</div>
			)}
		</div>
	);
}

interface FolderNodeProps {
	path: string;
	label: string;
	icon?: Icon;
	depth: number;
	entry?: boolean;
	expanded: Set<string>;
	onToggle: (path: string) => void;
	/** Records the folder as on screen until the returned cleanup runs. */
	registerVisible: (path: string) => () => void;
	current: string | null;
	follows: boolean;
}

function TreeAction({label, icon: ActionIcon, onClick}: {label: string; icon: Icon; onClick: () => void}) {
	return (
		<button
			type="button"
			aria-label={label}
			title={label}
			className="group/icon hover:bg-sidebar-selected flex size-6 items-center justify-center rounded-md transition-colors"
			onClick={onClick}
		>
			<ActionIcon size={12} weight="bold" className="text-sidebar-symbol group-hover/icon:text-sidebar-ink transition-colors" />
		</button>
	);
}

function FolderNode({
	path,
	label,
	icon,
	depth,
	entry = false,
	expanded,
	onToggle,
	registerVisible,
	current,
	follows
}: FolderNodeProps) {
	const {t} = useTranslation('navigation');
	const navigate = useSidebarNavigate();
	const openInNewTab = useOpenInNewTabAction();
	const {viewSettings} = useExplorer();
	const isOpen = expanded.has(path);
	const isCurrent = follows && current === path;
	const wingPath: WingPath = {Physical: {device_slug: 'local', path}};

	const {data, refetch} = useNormalizedQuery({
		query: 'files.directory_listing',
		input: {
			path: wingPath,
			limit: null,
			include_hidden: viewSettings.showHiddenFiles,
			sort_by: 'name',
			folders_first: true,
			sort_direction: 'Asc'
		},
		resourceType: 'file',
		pathScope: wingPath,
		enabled: isOpen,
		// One subscription per open folder used up the daemon's 100
		// connections once "expand" opened a few levels. The tree refetches
		// when a folder reopens, on window focus, and after the explorer's own
		// file operations (useRefetchFileListings), which covers its use.
		live: false,
		refetchInterval: (query) =>
			query.state.data &&
			(query.state.data as {files: File[]}).files.length === 0 &&
			query.state.dataUpdateCount < WARMUP_POLLS
				? 750
				: false
	});
	const children = ((data as {files: File[]} | undefined)?.files ?? []).filter(
		(file) => file.kind === 'Directory' && 'Physical' in file.wing_path
	);
	const missesCurrent =
		isOpen &&
		follows &&
		!!data &&
		!!current &&
		current !== path &&
		isWithin(current, path) &&
		!children.some((child) => 'Physical' in child.wing_path && isWithin(current, child.wing_path.Physical.path));
	useEffect(() => {
		if (!missesCurrent) return;
		let polls = 0;
		let timer: ReturnType<typeof setTimeout>;
		const schedule = () => {
			const wait = Math.min(MISSING_POLL_MS + polls * MISSING_POLL_STEP_MS, MISSING_POLL_MAX_MS);
			timer = setTimeout(() => {
				void refetch();
				if (++polls < MISSING_POLLS) schedule();
			}, wait);
		};
		schedule();
		return () => clearTimeout(timer);
	}, [missesCurrent, current, refetch]);
	const isLeaf = isOpen && !!data && children.length === 0;
	useEffect(() => (isLeaf ? undefined : registerVisible(path)), [isLeaf, path, registerVisible]);
	const RowIcon = icon ?? (isOpen ? FolderOpen : Folder);
	const url = explorerUrlForDirectory(path);

	return (
		<div
			role="treeitem"
			aria-label={label}
			aria-expanded={isLeaf ? undefined : isOpen}
			aria-selected={isCurrent}
			tabIndex={entry ? 0 : -1}
			className="outline-none focus-visible:[&>div:first-child]:inset-ring-2 focus-visible:[&>div:first-child]:inset-ring-accent"
			onKeyDown={(event) => {
				const item = event.currentTarget;
				if (event.target !== item || event.altKey || event.metaKey || event.ctrlKey) return;
				const tree = item.closest('[role="tree"]');
				if (!tree) return;
				const key = event.key;
				if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End', 'Enter', ' '].includes(key)) return;
				event.preventDefault();
				event.stopPropagation();
				if (key === 'Enter' || key === ' ') {
					navigate(url);
				} else if (key === 'ArrowRight') {
					if (!isOpen) onToggle(path);
					else item.querySelector<HTMLElement>('[role="treeitem"]')?.focus();
				} else if (key === 'ArrowLeft') {
					if (isOpen && !isLeaf) onToggle(path);
					else item.parentElement?.closest<HTMLElement>('[role="treeitem"]')?.focus();
				} else {
					const rows = Array.from(tree.querySelectorAll<HTMLElement>('[role="treeitem"]'));
					const next = rows.indexOf(item) + (key === 'ArrowDown' ? 1 : -1);
					const index = key === 'Home' ? 0 : key === 'End' ? rows.length - 1 : next;
					rows[index]?.focus();
				}
			}}
		>
			<div
				className={clsx(
					'group flex w-full cursor-default items-center gap-1 rounded-md py-1 pr-2 text-sm font-medium',
					isCurrent
						? 'bg-sidebar-selected text-sidebar-ink'
						: 'text-sidebar-ink-dull hover:bg-sidebar-selected/40 hover:text-sidebar-ink'
				)}
				style={{paddingLeft: 4 + depth * INDENT}}
				onClick={() => navigate(url)}
				onAuxClick={(e) => {
					if (e.button !== 1) return;
					e.preventDefault();
					openInNewTab(url, label);
				}}
				title={path}
			>
				<button
					type="button"
					aria-label={isOpen ? t('folderTree.collapse') : t('folderTree.expand')}
					tabIndex={-1}
					className={clsx(
						'flex size-4 shrink-0 items-center justify-center rounded-sm hover:bg-sidebar-selected',
						isLeaf && 'invisible'
					)}
					onClick={(e) => {
						e.stopPropagation();
						onToggle(path);
					}}
				>
					<CaretRight
						size={10}
						weight="bold"
						className={clsx('text-sidebar-symbol transition-transform', isOpen && 'rotate-90')}
					/>
				</button>
				<RowIcon size={16} weight={isCurrent ? 'fill' : 'regular'} className={clsx('shrink-0', isCurrent ? 'text-symbol-active' : 'text-sidebar-symbol')} />
				<span className="truncate">{label}</span>
			</div>
			{isOpen && children.length > 0 && (
				<div role="group">
					{children.map((child) => {
						const childPath = normalizeFolder(
							'Physical' in child.wing_path ? child.wing_path.Physical.path : ''
						);
						return (
							<FolderNode
								key={childPath}
								path={childPath}
								// `name` drops what looks like an extension, which folders keep.
								label={childPath.slice(childPath.lastIndexOf('/') + 1)}
								depth={depth + 1}
								expanded={expanded}
								onToggle={onToggle}
								registerVisible={registerVisible}
								current={current}
								follows={follows}
							/>
						);
					})}
				</div>
			)}
		</div>
	);
}
