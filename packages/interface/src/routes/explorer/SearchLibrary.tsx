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
		<section className="border-sidebar-line bg-sidebar-box/30 text-sidebar-ink max-h-[48vh] shrink-0 overflow-auto border-b p-3 text-sm">
			<div className="flex items-center justify-between">
				<strong>{t('search.libraryTools.title')}</strong>
				<button onClick={props.onClose}>
					{t('search.libraryTools.close')}
				</button>
			</div>
			<p className="text-sidebar-ink-dull my-2 text-xs">
				{t('search.libraryTools.help')}
			</p>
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
		</section>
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
		<fieldset
			disabled={mutation.isPending || busy}
			className="[&_button]:border-sidebar-line/60 [&_button:enabled:hover]:bg-sidebar-selected/40 [&_select]:border-sidebar-line/60 min-w-0 space-y-3 [&_button]:max-w-full [&_button]:rounded-md [&_button]:border [&_button]:px-2 [&_button]:py-1 [&_button]:break-words [&_button:disabled]:opacity-50 [&_select]:rounded-md [&_select]:py-1"
		>
			{error && (
				<p role="alert">
					{error}{' '}
					<button onClick={refresh}>
						{t('search.libraryTools.reload')}
					</button>
				</p>
			)}
			<div className="flex flex-wrap gap-2">
				<input
					className="bg-sidebar-box border-sidebar-line/60 max-w-full min-w-0 rounded-md px-2 py-1"
					maxLength={100}
					value={name}
					onChange={(e) => setName(e.target.value)}
					aria-label={t('search.libraryTools.name')}
					placeholder={t('search.libraryTools.name')}
				/>
				<button
					className="enabled:bg-accent enabled:text-white"
					disabled={!label || mode.type !== 'search'}
					onClick={saveSearch}
				>
					{t('search.libraryTools.save')}
				</button>
				<button
					disabled={!label}
					onClick={() =>
						save({
							collections: [
								...state.collections,
								{name: label, members: addMembers([], selected)}
							]
						})
					}
				>
					{t('search.libraryTools.create', {count: selected.length})}
				</button>
			</div>
			{state.saved.map((item, i) => (
				<div key={i} className="flex flex-wrap gap-2">
					<button
						className="text-left font-medium"
						onClick={() => void restore(item)}
					>
						{item.name} · {item.text}
					</button>
					<button
						disabled={!label}
						onClick={() =>
							save({
								saved: state.saved.map((s, j) =>
									i === j ? {...s, name: label} : s
								)
							})
						}
					>
						{t('search.libraryTools.rename')}
					</button>
					<button
						onClick={() =>
							save({saved: state.saved.filter((_, j) => i !== j)})
						}
					>
						{t('search.libraryTools.deleteSearch')}
					</button>
				</div>
			))}
			{state.collections.map((item, i) => (
				<details
					key={i}
					open={expanded === i}
					onToggle={(event) => {
						if (event.currentTarget.open) setExpanded(i);
						else setExpanded((prev) => (prev === i ? null : prev));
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
						<button
							disabled={!label}
							onClick={() =>
								save({
									collections: state.collections.map(
										(s, j) =>
											i === j ? {...s, name: label} : s
									)
								})
							}
						>
							{t('search.libraryTools.rename')}
						</button>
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
			<div className="flex flex-wrap items-center gap-2">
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
		</fieldset>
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
