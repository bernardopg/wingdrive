import {
	Bookmarks,
	ClockCounterClockwise,
	FolderSimplePlus,
	MagnifyingGlass
} from '@phosphor-icons/react';
import type {
	ExplorerSearchDefinition,
	File,
	FileByPathQuery,
	LocationsListOutput,
	SearchWorkspace
} from '@wingdrive/ts-client';
import {useState} from 'react';
import {useTabManager} from '../../components/TabManager';
import {
	useLibraryMutation,
	useLibraryQuery,
	useWingDriveClient
} from '../../contexts/WingDriveContext';
import {useTranslation} from '../../i18n';
import {useExplorer} from './context';
import {ExplorerDialog} from './ExplorerDialog';
import {findLocationRoot, parseSearch} from './hooks/searchQuery';
import {addMembers, restoreSettings, sameRoot} from './hooks/searchWorkspace';
import {useSelection} from './SelectionContext';

function Member({id, remove}: {id: string; remove: () => void}) {
	const {t} = useTranslation('explorer');
	const {openQuickPreview, navigateToPath} = useExplorer();
	const {data, isPending, isError} = useLibraryQuery(
		{type: 'files.by_id', input: {file_id: id}},
		{retry: false, staleTime: 0}
	);
	return (
		<div className="flex min-w-0 items-center gap-2">
			{data ? (
				<button
					className="truncate"
					onClick={() =>
						data.kind === 'Directory'
							? navigateToPath(data.wing_path)
							: openQuickPreview(id)
					}
				>
					{'Physical' in data.wing_path
						? data.wing_path.Physical.path
						: data.name}
				</button>
			) : (
				<span>
					{isPending
						? '…'
						: t(
								isError
									? 'search.libraryTools.unavailable'
									: 'search.libraryTools.missing'
							)}{' '}
					{id}
				</span>
			)}
			<button onClick={remove}>{t('search.libraryTools.remove')}</button>
		</div>
	);
}

type Props = {onRestore: (text: string) => void; onClose: () => void};

export function SearchLibrary(props: Props) {
	const {t} = useTranslation('explorer');
	const client = useWingDriveClient();
	const library = client.getCurrentLibraryId();
	const state = useLibraryQuery(
		{type: 'search.workspace', input: null},
		{gcTime: 0, retry: false, refetchOnMount: 'always'}
	);
	return (
		<ExplorerDialog
			title={t('search.libraryTools.title')}
			icon={<Bookmarks size={21} weight="duotone" />}
			close={props.onClose}
		>
			{state.isFetching ? (
				'…'
			) : !library ||
			  state.isError ||
			  !state.data ||
			  state.data.library_id !== library ? (
				<p role="alert">{t('search.libraryTools.unavailable')}</p>
			) : (
				<Editor
					key={library}
					{...props}
					state={state.data}
					refresh={() => void state.refetch()}
				/>
			)}
		</ExplorerDialog>
	);
}

function Editor({
	state,
	refresh,
	onRestore,
	onClose
}: Props & {state: SearchWorkspace; refresh: () => void}) {
	const {t} = useTranslation('explorer');
	const client = useWingDriveClient();
	const explorer = useExplorer();
	const {
		mode,
		currentPath,
		searchFilters,
		sortBy,
		sortDirection,
		viewSettings
	} = explorer;
	const {activeTabId, updateExplorerState} = useTabManager();
	const {selectedFiles} = useSelection();
	const {data} = useLibraryQuery({type: 'locations.list', input: null});
	const locations = data?.locations ?? [];
	const mutation = useLibraryMutation('search.save_workspace');
	const [name, setName] = useState('');
	const [collectionName, setCollectionName] = useState('');
	const [error, setError] = useState('');
	const [busy, setBusy] = useState(false);
	const [expanded, setExpanded] = useState<number | null>(null);
	const label = name.trim();
	const save = (changes: Partial<SearchWorkspace>) => {
		if (client.getCurrentLibraryId() !== state.library_id) return;
		mutation.mutate(
			{...state, ...changes},
			{
				onSuccess: refresh,
				onError: () => setError(t('search.libraryTools.writeError'))
			}
		);
	};
	const currentRoot = (mode.type === 'search' && mode.pinned) || currentPath;
	const locationRoot = findLocationRoot(currentRoot, locations);
	const location = locations.find((item) => item.wing_path === locationRoot);
	const invalid = () => setError(t('search.libraryTools.repair'));
	function saveSearch() {
		if (
			mode.type !== 'search' ||
			!mode.query ||
			'error' in parseSearch(mode.query, searchFilters)
		)
			return invalid();
		const root =
			mode.scope === 'library'
				? null
				: mode.scope === 'folder'
					? currentRoot
					: locationRoot;
		if (
			mode.scope !== 'library' &&
			(!root || !location?.is_available || !('Physical' in root))
		)
			return invalid();
		const {
			modified,
			contentTypes,
			fileTypes,
			includeHidden,
			size,
			byTopic,
			semantic
		} = searchFilters;
		save({
			saved: [
				...state.saved,
				{
					name: label,
					text: mode.query,
					root,
					location_id: root ? location?.id : null,
					folder: mode.scope === 'folder',
					sort_by: sortBy,
					direction: sortDirection,
					filters: {
						content_types: contentTypes,
						file_types: fileTypes,
						include_hidden:
							includeHidden ?? viewSettings.showHiddenFiles,
						date_range: modified
							? {field: 'ModifiedAt', start: modified.since}
							: null
					},
					semantic: !!semantic,
					by_topic: !!byTopic,
					size_preset: size,
					date_preset: modified?.preset
				}
			]
		});
	}
	async function restore(item: ExplorerSearchDefinition) {
		setBusy(true);
		try {
			const fresh = await client.execute<null, LocationsListOutput>(
				'query:locations.list',
				null,
				state.library_id
			);
			const settings = restoreSettings(item, fresh.locations);
			if (
				!settings ||
				'error' in parseSearch(item.text, settings.filters)
			)
				return invalid();
			const root = item.root;
			if (root && 'Physical' in root) {
				const owner = findLocationRoot(root, fresh.locations);
				if (
					!owner ||
					!fresh.locations.some(
						(loc) =>
							loc.id === item.location_id &&
							loc.wing_path === owner
					)
				)
					return invalid();
				if (item.folder && !sameRoot(root, owner)) {
					const file = await client.execute<
						FileByPathQuery,
						File | null
					>(
						'query:files.by_path',
						{path: root.Physical.path},
						state.library_id
					);
					if (
						!file ||
						file.kind !== 'Directory' ||
						!sameRoot(root, file.wing_path)
					)
						return invalid();
				}
			}
			if (client.getCurrentLibraryId() !== state.library_id) return;
			updateExplorerState(activeTabId, {
				sortBy: settings.sortBy,
				sortDirection: item.direction
			});
			explorer.setSearchFilters(settings.filters);
			explorer.enterSearchMode(
				item.text,
				item.folder ? 'folder' : root ? 'location' : 'library',
				root ?? undefined
			);
			onRestore(item.text);
			onClose();
		} catch {
			invalid();
		} finally {
			setBusy(false);
		}
	}
	const collection = (index: number, members: string[]) =>
		save({
			collections: state.collections.map((c, i) =>
				i === index ? {...c, members} : c
			)
		});
	const selected = selectedFiles.map((f) => f.id);
	return (
		<fieldset disabled={mutation.isPending || busy} className="space-y-3">
			{error && (
				<p role="alert">
					{error}{' '}
					<button onClick={refresh}>
						{t('search.libraryTools.reload')}
					</button>
				</p>
			)}
			<div className="space-y-2">
				<h3 className="tool-heading">
					<MagnifyingGlass size={17} />
					{t('search.libraryTools.saved')}
				</h3>
				{mode.type === 'search' ? (
					<form
						className="save-line"
						onSubmit={(e) => {
							e.preventDefault();
							if (label) saveSearch();
						}}
					>
						<input
							aria-label={t('search.libraryTools.searchName')}
							placeholder={t('search.libraryTools.searchName')}
							value={name}
							onChange={(e) => setName(e.target.value)}
							maxLength={100}
						/>
						<button className="primary" disabled={!label}>
							{t('search.libraryTools.save')}
						</button>
					</form>
				) : (
					!state.saved.length && (
						<p className="subtle">
							{t('search.libraryTools.startHint')}
						</p>
					)
				)}

				{state.saved.map((item, i) => (
					<div key={i} className="flex flex-wrap gap-2">
						<button
							className="list-action"
							onClick={() => void restore(item)}
						>
							<span>{item.name}</span>
							<span className="subtle">{item.text}</span>
						</button>
						<Rename
							value={item.name}
							commit={(next) =>
								save({
									saved: state.saved.map((s, j) =>
										i === j ? {...s, name: next} : s
									)
								})
							}
						/>
						<button
							onClick={() =>
								save({
									saved: state.saved.filter((_, j) => i !== j)
								})
							}
						>
							{t('search.libraryTools.deleteSearch')}
						</button>
					</div>
				))}
			</div>
			<div className="tool-row">
				<h3 className="tool-heading">
					<FolderSimplePlus size={18} />
					{t('search.libraryTools.collections')}
				</h3>
				<form
					className="save-line"
					onSubmit={(e) => {
						e.preventDefault();
						if (collectionName.trim())
							save({
								collections: [
									...state.collections,
									{
										name: collectionName.trim(),
										members: addMembers([], selected)
									}
								]
							});
					}}
				>
					<input
						maxLength={100}
						value={collectionName}
						onChange={(e) => setCollectionName(e.target.value)}
						aria-label={t('search.libraryTools.collectionName')}
						placeholder={t('search.libraryTools.collectionName')}
					/>
					<button
						className={mode.type === 'search' ? '' : 'primary'}
						disabled={!collectionName.trim()}
					>
						{selected.length
							? t('search.libraryTools.create', {
									count: selected.length
								})
							: t('search.libraryTools.newCollection')}
					</button>
				</form>
				{state.collections.map((item, i) => (
					<details
						key={i}
						open={expanded === i}
						onToggle={(event) => {
							if (event.currentTarget.open) setExpanded(i);
							else
								setExpanded((prev) =>
									prev === i ? null : prev
								);
						}}
					>
						<summary className="cursor-pointer">
							{item.name} ({item.members.length})
						</summary>
						<div className="my-2 flex flex-wrap gap-2">
							<button
								disabled={!selected.length}
								onClick={() =>
									collection(
										i,
										addMembers(item.members, selected)
									)
								}
							>
								{t('search.libraryTools.add')}
							</button>
							<Rename
								value={item.name}
								commit={(next) =>
									save({
										collections: state.collections.map(
											(s, j) =>
												i === j ? {...s, name: next} : s
										)
									})
								}
							/>
							<button
								onClick={() =>
									save({
										collections: state.collections.filter(
											(_, j) => i !== j
										)
									})
								}
							>
								{t('search.libraryTools.deleteCollection')}
							</button>
						</div>
						{expanded === i && (
							<Members
								members={item.members}
								remove={(id) =>
									collection(
										i,
										item.members.filter((m) => m !== id)
									)
								}
							/>
						)}
					</details>
				))}
			</div>
			<div className="tool-row flex flex-wrap items-center gap-2">
				<ClockCounterClockwise size={17} className="text-accent" />
				<label>
					{t('search.libraryTools.history')}{' '}
					<select
						className="bg-sidebar-box"
						value={state.history_limit}
						onChange={(e) =>
							save({
								history_limit: Number(e.target.value),
								recent: state.recent.slice(
									0,
									Number(e.target.value)
								)
							})
						}
					>
						<option value={0}>
							{t('search.libraryTools.off')}
						</option>
						{[5, 10, 25, 50].map((n) => (
							<option key={n}>{n}</option>
						))}
					</select>
				</label>
				{state.recent.length > 0 && (
					<>
						<select
							aria-label={t('search.libraryTools.recent')}
							className="bg-sidebar-box max-w-60"
							value=""
							onChange={(e) => {
								if (!e.target.value) return;
								explorer.setSearchFilters({});
								explorer.enterSearchMode(
									e.target.value,
									'folder'
								);
								onRestore(e.target.value);
								onClose();
							}}
						>
							<option value="">
								{t('search.libraryTools.recent')}
							</option>
							{state.recent.map((q) => (
								<option key={q}>{q}</option>
							))}
						</select>
						<button onClick={() => save({recent: []})}>
							{t('search.libraryTools.clear')}
						</button>
					</>
				)}
			</div>
			<details className="subtle">
				<summary>{t('search.libraryTools.syntax')}</summary>
				<p>{t('search.libraryTools.help')}</p>
			</details>
		</fieldset>
	);
}

function Rename({
	value,
	commit
}: {
	value: string;
	commit: (name: string) => void;
}) {
	const {t} = useTranslation('explorer');
	const [draft, setDraft] = useState<string | null>(null);
	if (draft === null)
		return (
			<button onClick={() => setDraft(value)}>
				{t('search.libraryTools.rename')}
			</button>
		);
	return (
		<form
			className="save-line"
			onSubmit={(e) => {
				e.preventDefault();
				if (draft.trim()) commit(draft.trim());
			}}
		>
			<input
				aria-label={t('search.libraryTools.name')}
				value={draft}
				onChange={(e) => setDraft(e.target.value)}
				maxLength={100}
			/>
			<button disabled={!draft.trim() || draft.trim() === value}>
				{t('search.libraryTools.rename')}
			</button>
			<button type="button" onClick={() => setDraft(null)}>
				{t('search.cancel')}
			</button>
		</form>
	);
}

function Members({
	members,
	remove
}: {
	members: string[];
	remove: (id: string) => void;
}) {
	const [limit, setLimit] = useState(20);
	const {t} = useTranslation('explorer');
	return (
		<>
			{members.slice(0, limit).map((id) => (
				<Member key={id} id={id} remove={() => remove(id)} />
			))}
			{limit < members.length && (
				<button onClick={() => setLimit(limit + 20)}>
					{t('search.libraryTools.more')}
				</button>
			)}
		</>
	);
}
