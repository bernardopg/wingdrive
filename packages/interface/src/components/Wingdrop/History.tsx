import {CaretDown, CaretRight, CheckCircle, DownloadSimple, FolderOpen, PaperPlaneTilt, WarningCircle} from '@phosphor-icons/react';
import {toast} from '@wingdrive/primitives';
import type {WingdropHistoryEntry} from '@wingdrive/ts-client';
import {useId, useState} from 'react';

import {usePlatform} from '../../contexts/PlatformContext';
import {useCoreMutation, useCoreQuery, useLibraryMutation} from '../../contexts/WingDriveContext';
import {useEvent} from '../../hooks/useEvent';
import {uiLocale, useTranslation} from '../../i18n';
import {formatBytes} from '../../routes/explorer/utils';
import {confirmDialog} from '../modals/ConfirmDialog';
import {describeEnd} from './wingdropErrors';

/** Entries shown at first, and added with each press on "Show more". */
const ENTRIES = 10;
const FILES = 100;
/** The daemon returns no more files than this at once. */
const MAX_FILES = 1000;

const textButton =
	'border-app-line hover:bg-app-hover focus-visible:ring-accent rounded-lg border px-3 py-1.5 text-xs font-medium outline-none focus-visible:ring-2 disabled:opacity-50';
const iconButton =
	'hover:bg-app-hover focus-visible:ring-accent shrink-0 rounded-lg p-2 outline-none focus-visible:ring-2';

const messageOf = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** Drops of this device that ended, also before a restart. */
export function WingdropHistory() {
	const {t} = useTranslation('dialogs');
	const [limit, setLimit] = useState(ENTRIES);
	const clear = useCoreMutation('network.wingdrop.clear_history');
	const {data, error, isLoading, isFetching, refetch} = useCoreQuery(
		{type: 'network.wingdrop.history', input: {device_id: null, before: null, limit}},
		{retry: false, placeholderData: (previous) => previous, refetchOnWindowFocus: 'always'}
	);
	useEvent(['WingdropUpdated', 'WingdropSendUpdated', 'WingdropHistoryCleared'], () => void refetch());

	const remove = async (dropId: string | null) => {
		try {
			await clear.mutateAsync({drop_id: dropId});
			await refetch();
		} catch (error) {
			toast.error(t('wingdrop.history.clearFailed', {error: messageOf(error)}));
		}
	};
	const clearAll = async () => {
		const confirmed = await confirmDialog({
			title: t('wingdrop.history.clearTitle'),
			body: <p>{t('wingdrop.history.clearBody')}</p>,
			confirmLabel: t('wingdrop.history.clear')
		});
		if (confirmed) await remove(null);
	};

	return (
		<section aria-labelledby="wingdrop-history" className="border-app-line bg-app-box rounded-xl border">
			<div className="border-app-line flex items-center gap-3 border-b px-4 py-3">
				<div className="min-w-0 flex-1">
					<h2 id="wingdrop-history" className="text-sm font-semibold">{t('wingdrop.history.title')}</h2>
					<p className="text-ink-dull mt-0.5 text-xs">{t('wingdrop.history.description')}</p>
				</div>
				{!!data?.entries.length && (
					<button type="button" className={`${textButton} shrink-0`} disabled={clear.isPending} onClick={() => void clearAll()}>
						{t('wingdrop.history.clear')}
					</button>
				)}
			</div>
			{!data ? (
				isLoading ? (
					<p role="status" className="text-ink-dull px-4 py-3 text-sm">{t('wingdrop.history.loading')}</p>
				) : (
					<div className="px-4 py-3 text-sm">
						<p role="alert" className="text-ink-dull">
							{t('wingdrop.history.loadFailed', {error: messageOf(error)})}
						</p>
						<button
							type="button"
							className="text-link focus-visible:ring-accent mt-1 rounded underline outline-none focus-visible:ring-2"
							onClick={() => void refetch()}
						>
							{t('wingdrop.trust.retry')}
						</button>
					</div>
				)
			) : data.entries.length === 0 ? (
				<p className="text-ink-dull px-4 py-3 text-sm">{t('wingdrop.history.empty')}</p>
			) : (
				<ul className="divide-app-line divide-y">
					{data.entries.map((entry) => (
						<HistoryEntry key={entry.drop_id} entry={entry} onRemove={() => void remove(entry.drop_id)} />
					))}
				</ul>
			)}
			{data?.next && (
				<div className="border-app-line border-t px-4 py-3 text-center">
					<button type="button" className={textButton} disabled={isFetching} onClick={() => setLimit(limit + ENTRIES)}>
						{t('wingdrop.history.showMore')}
					</button>
				</div>
			)}
		</section>
	);
}

function HistoryEntry({entry, onRemove}: {entry: WingdropHistoryEntry; onRemove: () => void}) {
	const {t} = useTranslation('dialogs');
	const reveal = useReveal();
	const retry = useLibraryMutation('network.wingdrop.retry');
	const [open, setOpen] = useState(false);
	const filesId = useId();

	const {device_name: name, items, result} = entry;
	const sent = entry.direction === 'sent';
	const fileCount = Number(entry.file_count);
	const arrived = Number(entry.arrived_files);
	const date = new Date(entry.ended_at).toLocaleString(uiLocale(), {dateStyle: 'medium', timeStyle: 'short'});
	const [first] = items;
	const more = Number(entry.item_count) - 1;
	const title = !first
		? ''
		: more > 0
			? t('wingdrop.history.items', {name: first.name, count: more})
			: first.name;
	const failed = result === 'failed' || result === 'expired';
	const Icon = failed ? WarningCircle : result === 'completed' ? CheckCircle : sent ? PaperPlaneTilt : DownloadSimple;
	const there = items.find((item) => item.exists && item.path);
	// What was sent is where it always was, so only what arrived is worth a warning.
	const gone = !sent && arrived > 0 && !there && items.some((item) => item.path);

	const sendAgain = async () => {
		try {
			const {gone_files: goneFiles} = await retry.mutateAsync({drop_id: entry.drop_id});
			toast.info(t('wingdrop.history.retryStarted', {name}));
			if (Number(goneFiles) > 0) toast.warning(t('wingdrop.history.gone', {count: Number(goneFiles)}));
		} catch (error) {
			toast.error(t('wingdrop.history.retryFailed', {error: messageOf(error)}));
		}
	};

	return (
		<li className="px-4 py-3">
			<div className="flex items-start gap-3">
				<Icon
					aria-hidden="true"
					className={`mt-0.5 size-5 shrink-0 ${failed ? 'text-status-error' : result === 'completed' ? 'text-link' : 'text-symbol'}`}
				/>
				<div className="min-w-0 flex-1">
					<p className="text-ink truncate text-sm font-medium" title={title}>{title}</p>
					<p className="text-ink-dull mt-0.5 text-xs">
						{t(sent ? 'wingdrop.history.to' : 'wingdrop.history.from', {name})}
						{' · '}
						<time dateTime={entry.ended_at}>{date}</time>
						{' · '}
						{t('wingdrop.summary', {count: fileCount, size: formatBytes(Number(entry.total_bytes))})}
					</p>
					<p className={`mt-0.5 text-xs [overflow-wrap:anywhere] ${failed ? 'text-status-error' : 'text-ink-dull'}`}>
						{describeEnd(entry)}
						{result === 'failed' && ` · ${t('wingdrop.history.arrived', {arrived, count: fileCount})}`}
						{gone && ` · ${t('wingdrop.history.folderGone')}`}
					</p>
					<div className="mt-2 flex flex-wrap items-center gap-2">
						<button
							type="button"
							aria-expanded={open}
							aria-controls={open ? filesId : undefined}
							className="text-ink-dull hover:text-ink focus-visible:ring-accent flex items-center gap-1 rounded text-xs font-medium outline-none focus-visible:ring-2"
							onClick={() => setOpen(!open)}
						>
							{open ? <CaretDown size={12} className="text-symbol" /> : <CaretRight size={12} className="text-symbol" />}
							{t('wingdrop.history.files')}
						</button>
						{entry.can_retry && (
							<button type="button" className={textButton} disabled={retry.isPending} onClick={() => void sendAgain()}>
								{t(arrived > 0 ? 'wingdrop.history.sendMissing' : 'wingdrop.history.sendAgain')}
							</button>
						)}
					</div>
				</div>
				{reveal && there?.path && (
					<button
						type="button"
						aria-label={t('wingdrop.showInFolder')}
						title={t('wingdrop.showInFolder')}
						className={iconButton}
						onClick={() => void reveal(there.path!)}
					>
						<FolderOpen size={16} className="text-symbol" />
					</button>
				)}
			</div>
			{open && (
				<div id={filesId} className="mt-2 pl-8">
					<HistoryFiles entry={entry} label={t('wingdrop.history.filesOf', {name, date})} />
					<button
						type="button"
						className="text-ink-dull hover:text-ink focus-visible:ring-accent mt-2 rounded text-xs underline outline-none focus-visible:ring-2"
						onClick={onRemove}
					>
						{t('wingdrop.history.remove')}
					</button>
				</div>
			)}
		</li>
	);
}

/** Each file of a drop, those that did not arrive first. */
function HistoryFiles({entry, label}: {entry: WingdropHistoryEntry; label: string}) {
	const {t} = useTranslation('dialogs');
	const reveal = useReveal();
	const [limit, setLimit] = useState(FILES);
	const {data, error, isFetching} = useCoreQuery(
		{
			type: 'network.wingdrop.history_files',
			input: {drop_id: entry.drop_id, arrived: null, offset: null, limit}
		},
		// Files move while the list is closed.
		{retry: false, staleTime: 0, placeholderData: (previous) => previous}
	);
	if (!data) {
		return error ? (
			<p role="alert" className="text-ink-dull text-xs">{t('wingdrop.history.filesFailed', {error: messageOf(error)})}</p>
		) : (
			<p role="status" className="text-ink-dull text-xs">{t('wingdrop.history.loadingFiles')}</p>
		);
	}
	const hidden = Number(data.total) - data.files.length;
	const rest = hidden + Number(data.unlisted);
	return (
		<>
			<ul aria-label={label} className="max-h-60 space-y-1 overflow-auto">
				{data.files.map((file) => (
					<li key={file.name} className="flex items-center gap-2 text-xs">
						<span className="text-ink min-w-0 flex-1 truncate" title={file.path}>{file.name}</span>
						<span className="text-ink-dull shrink-0">{formatBytes(Number(file.size))}</span>
						<span className={`shrink-0 ${file.arrived ? 'text-ink-dull' : 'text-status-error'}`}>
							{t(
								!file.arrived
									? 'wingdrop.history.fileMissing'
									: file.exists
										? 'wingdrop.history.fileArrived'
										: 'wingdrop.history.fileGone'
							)}
						</span>
						{reveal && file.exists && (
							<button
								type="button"
								aria-label={`${t('wingdrop.showInFolder')}: ${file.name}`}
								title={t('wingdrop.showInFolder')}
								className="hover:bg-app-hover focus-visible:ring-accent shrink-0 rounded p-1 outline-none focus-visible:ring-2"
								onClick={() => void reveal(file.path)}
							>
								<FolderOpen size={14} className="text-symbol" />
							</button>
						)}
					</li>
				))}
			</ul>
			{rest > 0 && (
				<p className="text-ink-dull mt-1 text-xs">
					{t('wingdrop.history.unlisted', {count: rest})}
					{hidden > 0 && limit < MAX_FILES && (
						<button
							type="button"
							disabled={isFetching}
							className="text-link focus-visible:ring-accent ml-2 rounded underline outline-none focus-visible:ring-2"
							onClick={() => setLimit(Math.min(MAX_FILES, limit * 4))}
						>
							{t('wingdrop.history.showMore')}
						</button>
					)}
				</p>
			)}
		</>
	);
}

/** Shows a file in the file manager; undefined where there is none, such as a browser. */
function useReveal() {
	const {t} = useTranslation('dialogs');
	const {revealFile} = usePlatform();
	return (
		revealFile &&
		(async (path: string) => {
			try {
				await revealFile(path);
			} catch (error) {
				toast.error(t('wingdrop.history.showFailed', {error: messageOf(error)}));
			}
		})
	);
}
