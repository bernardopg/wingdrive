import {ArrowUp, File as FileIcon, Folder, HardDrives} from '@phosphor-icons/react';
import {Dialog, dialogManager, RadixCheckbox, useDialog, type UseDialogProps} from '@wingdrive/primitives';
import type {File, WingPath} from '@wingdrive/ts-client';
import {useCallback, useState} from 'react';
import {useForm} from 'react-hook-form';

import {usePlatform} from '../../contexts/PlatformContext';
import {useLibraryQuery} from '../../contexts/WingDriveContext';
import {useTranslation} from '../../i18n';
import {entryName} from '../FilePicker/filePicker';

/** Polls while a folder the indexer has not seen yet still lists empty. */
const WARMUP_POLLS = 6;

/**
 * Asks for the files to send, as paths on the device that runs the daemon; none when it is
 * cancelled. The desktop shows the file picker of the system. A browser cannot give the daemon a
 * path, so there the dialog lists the folders of the server.
 */
export function usePickFiles(): (title: string) => Promise<string[]> {
	const platform = usePlatform();
	return useCallback(
		async (title) => {
			if (!platform.openFilePickerDialog) return pickServerFiles(title);
			const picked = await platform.openFilePickerDialog({title, multiple: true});
			return (Array.isArray(picked) ? picked : [picked]).filter((path) => !!path) as string[];
		},
		[platform]
	);
}

function pickServerFiles(title: string): Promise<string[]> {
	return new Promise((resolve) => {
		void dialogManager
			.create((props: UseDialogProps) => <ServerFilesDialog {...props} title={title} onPick={resolve} />)
			// Closed in any other way, Escape included.
			.then(() => resolve([]));
	});
}

/** The path of an item on the device that runs the daemon. */
function localPath(path: WingPath, slug: string | undefined): string | null {
	if (!('Physical' in path)) return null;
	const {device_slug, path: local} = path.Physical;
	return device_slug === 'local' || device_slug === slug ? local : null;
}

/** The folder above, or null when `path` is the top of a disk. */
export function parentFolder(path: string): string | null {
	const trimmed = path.replace(/[\\/]+$/, '');
	const cut = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'));
	if (cut < 0) return null;
	// "/home" is in "/", and "C:\Users" in "C:\".
	const parent = trimmed.slice(0, cut);
	return parent === '' || /^[A-Za-z]:$/.test(parent) ? trimmed.slice(0, cut + 1) : parent;
}

const rowClass =
	'hover:bg-app-hover focus-visible:ring-accent flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm outline-none focus-visible:ring-2';

function ServerFilesDialog(props: UseDialogProps & {title: string; onPick(paths: string[]): void}) {
	const {t} = useTranslation('dialogs');
	const dialog = useDialog(props);
	const form = useForm();
	/** Null shows the places to start from. */
	const [folder, setFolder] = useState<string | null>(null);
	const [picked, setPicked] = useState<ReadonlySet<string>>(() => new Set());

	const {data: devices} = useLibraryQuery({
		type: 'devices.list',
		input: {include_offline: true, include_details: false}
	});
	const server = devices?.find((device) => device.is_current);

	const toggle = (path: string) =>
		setPicked((previous) => {
			const next = new Set(previous);
			if (!next.delete(path)) next.add(path);
			return next;
		});

	return (
		<Dialog
			dialog={dialog}
			form={form}
			title={props.title}
			icon={<HardDrives size={20} weight="fill" className="text-accent" />}
			ctaLabel={t('wingdrop.serverFiles.choose', {count: picked.size})}
			submitDisabled={picked.size === 0}
			closeLabel={t('common.cancel')}
			onSubmit={form.handleSubmit(() => {
				props.onPick([...picked]);
				dialogManager.setState(props.id, {open: false});
			})}
			formClassName="!w-[min(520px,94vw)] !max-w-none"
		>
			<div className="flex flex-col gap-2 py-3">
				<p className="text-ink-dull text-xs leading-relaxed">
					{t('wingdrop.serverFiles.hint', {name: server?.name ?? t('wingdrop.serverFiles.server')})}
				</p>
				{folder !== null && (
					<div className="flex items-center gap-2">
						<button
							type="button"
							aria-label={t('wingdrop.serverFiles.up')}
							title={t('wingdrop.serverFiles.up')}
							onClick={() => setFolder(parentFolder(folder))}
							className="border-app-line hover:bg-app-hover focus-visible:ring-accent shrink-0 rounded-md border p-1.5 outline-none focus-visible:ring-2"
						>
							<ArrowUp size={14} weight="bold" aria-hidden="true" />
						</button>
						<span className="text-ink-dull truncate text-xs" title={folder}>
							{folder}
						</span>
					</div>
				)}
				<div className="bg-app-box border-app-line h-64 overflow-y-auto rounded-md border p-1">
					{folder === null ? (
						<Places slug={server?.slug} onOpen={setFolder} />
					) : (
						<FolderContents
							key={folder}
							folder={folder}
							slug={server?.slug}
							picked={picked}
							onOpen={setFolder}
							onToggle={toggle}
						/>
					)}
				</div>
			</div>
		</Dialog>
	);
}

function Places({slug, onOpen}: {slug: string | undefined; onOpen(path: string): void}) {
	const {t} = useTranslation('dialogs');
	const {data} = useLibraryQuery({type: 'locations.list', input: null});
	const locations = (data?.locations ?? []).flatMap((location) => {
		const path = localPath(location.wing_path, slug);
		return path ? [{id: location.id, name: location.name, path}] : [];
	});
	return (
		<ul>
			{locations.map(({id, name, path}) => (
				<li key={id}>
					<button type="button" className={rowClass} title={path} onClick={() => onOpen(path)}>
						<Folder size={16} weight="fill" className="text-accent shrink-0" aria-hidden="true" />
						<span className="truncate">{name}</span>
					</button>
				</li>
			))}
			<li>
				<button type="button" className={rowClass} onClick={() => onOpen('/')}>
					<HardDrives size={16} className="text-ink-dull shrink-0" aria-hidden="true" />
					<span className="truncate">{t('wingdrop.serverFiles.computer')}</span>
				</button>
			</li>
		</ul>
	);
}

function FolderContents({
	folder,
	slug,
	picked,
	onOpen,
	onToggle
}: {
	folder: string;
	slug: string | undefined;
	picked: ReadonlySet<string>;
	onOpen(path: string): void;
	onToggle(path: string): void;
}) {
	const {t} = useTranslation('dialogs');
	const {data, error} = useLibraryQuery(
		{
			type: 'files.directory_listing',
			input: {
				path: {Physical: {device_slug: 'local', path: folder}},
				limit: null,
				include_hidden: false,
				sort_by: 'name',
				folders_first: true
			}
		},
		{
			retry: false,
			refetchOnMount: 'always',
			refetchInterval: (query) =>
				query.state.data?.files.length === 0 && query.state.dataUpdateCount < WARMUP_POLLS ? 750 : false
		}
	);
	const note = (text: string) => (
		<p role="status" className="text-ink-dull p-2 text-xs">
			{text}
		</p>
	);
	if (error) return note(t('wingdrop.serverFiles.failed', {error: error.message}));
	if (!data) return note(t('wingdrop.serverFiles.loading'));
	const entries = data.files.flatMap((file: File) => {
		const path = localPath(file.wing_path, slug);
		return path ? [{file, path}] : [];
	});
	if (entries.length === 0) return note(t('wingdrop.serverFiles.empty'));
	return (
		<ul>
			{entries.map(({file, path}) => (
				<li key={path}>
					{file.kind === 'Directory' ? (
						<button type="button" className={rowClass} onClick={() => onOpen(path)}>
							<Folder size={16} weight="fill" className="text-accent shrink-0" aria-hidden="true" />
							<span className="truncate">{entryName(file)}</span>
						</button>
					) : (
						<div className="flex items-center gap-2 px-2 py-1.5 text-sm">
							<FileIcon size={16} className="text-ink-dull shrink-0" aria-hidden="true" />
							<RadixCheckbox
								checked={picked.has(path)}
								onCheckedChange={() => onToggle(path)}
								label={entryName(file)}
							/>
						</div>
					)}
				</li>
			))}
		</ul>
	);
}
