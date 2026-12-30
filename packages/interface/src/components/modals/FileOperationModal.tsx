import {
	ArrowRight,
	ArrowsLeftRight,
	CircleNotch,
	Copy as CopyIcon,
	Files,
	FolderOpen,
	Warning
} from '@phosphor-icons/react';
import {
	Button,
	Dialog,
	dialogManager,
	useDialog,
	type UseDialogProps
} from '@wingdrive/primitives';
import type {File as FileType, WingPath} from '@wingdrive/ts-client';
import {useEffect, useRef, useState} from 'react';
import {useForm} from 'react-hook-form';
import {getCurrentPlatform, toDisplayString} from '../../util/keybinds/platform';
import {
	useLibraryMutation,
	useLibraryQuery
} from '../../contexts/WingDriveContext';
import {
	summarizeFileOperation,
	type FileOperationOutcome
} from '../../hooks/fileOperationOutcome';
import {useAdminRetry} from '../../hooks/adminRetry';
import {useRefetchFileListings} from '../../hooks/useRefetchFileListings';
import {useUndo} from '../../hooks/useUndo';
import {useWaitForJob} from '../../hooks/useWaitForJob';
import {File, FileStack} from '../../routes/explorer/File';
import {formatBytes} from '../../routes/explorer/utils';
import {i18n, useTranslation} from '../../i18n';

interface FileOperationDialogProps {
	id: number;
	operation: 'copy' | 'move';
	sources: WingPath[];
	destination: WingPath;
	onComplete?: () => void;
	validateDrop?: () => Promise<void>;
	onSettled?: () => void;
	/** Start right away when no source name already exists at the destination. */
	confirmOnlyOnConflict?: boolean;
}

function baseName(path: WingPath): string | null {
	if ('Cloud' in path) {
		const p = path.Cloud.path.replace(/\/+$/, '');
		return p.slice(p.lastIndexOf('/') + 1) || null;
	}
	if (!('Physical' in path)) return null;
	const p = path.Physical.path.replace(/[\\/]+$/, '');
	return p.slice(Math.max(p.lastIndexOf('/'), p.lastIndexOf('\\')) + 1);
}

/** The folder a device path sits in, without a trailing separator. */
function parentFolder(path: string): string {
	const p = path.replace(/[\\/]+$/, '');
	return p.slice(0, Math.max(p.lastIndexOf('/'), p.lastIndexOf('\\')));
}

/**
 * Whether every source already sits in the destination folder, as when a file is copied and
 * pasted in the same folder. Paths read from the system clipboard carry the `local` device.
 */
function pastesIntoOwnFolder(sources: WingPath[], destination: WingPath): boolean {
	if (!('Physical' in destination) || sources.length === 0) return false;
	const folder = destination.Physical.path.replace(/[\\/]+$/, '');
	return sources.every(
		(source) =>
			'Physical' in source &&
			(source.Physical.device_slug === destination.Physical.device_slug ||
				source.Physical.device_slug === 'local') &&
			parentFolder(source.Physical.path) === folder
	);
}

type ConflictResolution = 'Overwrite' | 'AutoModifyName' | 'Skip' | 'Abort';

type DialogPhase =
	| {type: 'form'}
	| {type: 'executing'}
	| {type: 'error'; message: string}
	| {type: 'outcome'; outcome: FileOperationOutcome};

// The mode shortcuts accept Cmd or Ctrl; show the one this platform uses.
function modeShortcut(key: '1' | '2'): string {
	return toDisplayString({modifiers: ['Cmd'], key}, getCurrentPlatform());
}

export function useFileOperationDialog() {
	return (options: Omit<FileOperationDialogProps, 'id'>) => {
		return dialogManager.create((props: UseDialogProps) => (
			<FileOperationDialog
				{...(props as FileOperationDialogProps)}
				{...options}
			/>
		));
	};
}

function FileOperationDialog(props: FileOperationDialogProps) {
	const {t} = useTranslation('dialogs');
	const dialog = useDialog(props);
	const form = useForm();
	const [phase, setPhase] = useState<DialogPhase>({type: 'form'});
	const [operation, setOperation] = useState<'copy' | 'move'>(
		props.operation
	);
	// A copy pasted next to its source would only be skipped; keep both, as file managers do.
	const ownFolder = pastesIntoOwnFolder(props.sources, props.destination);
	const [conflictResolution, setConflictResolution] =
		useState<ConflictResolution>(
		ownFolder && props.operation === 'copy' ? 'AutoModifyName' : 'Skip'
	);

	const copyFiles = useLibraryMutation('files.copy');
	const waitForJob = useWaitForJob();
	const refetchListings = useRefetchFileListings();
	const undo = useUndo();
	const adminRetry = useAdminRetry();

	// Fixed-length slots keep the hook count constant (Rules of Hooks): mapping
	// over a variable number of sources made React reorder query state whenever
	// the selection size changed while the dialog was open.
	const sourceSlots = Array.from({length: 3}, (_, i) => {
		const source = props.sources[i];
		return source && 'Physical' in source ? source.Physical.path : null;
	});

	const sourceFileQueries = sourceSlots.map((path) =>
		useLibraryQuery(
			{type: 'files.by_path', input: {path: path ?? ''}},
			{enabled: !!path}
		)
	);

	const sourceFiles = sourceFileQueries
		.map((q) => q.data)
		.filter((f): f is FileType => f !== undefined && f !== null);

	// Fetch destination folder info
	const destPath: string | null =
		'Physical' in props.destination
			? props.destination.Physical.path
			: null;

	const {data: destFile} = useLibraryQuery(
		{type: 'files.by_path', input: {path: destPath!}},
		{enabled: !!destPath}
	);

	// Check if any source is the same as destination
	const hasSameSourceDest = props.sources.some((source) => {
		if ('Physical' in source && 'Physical' in props.destination) {
			return source.Physical.path === props.destination.Physical.path;
		}
		return false;
	});

	// A paste without name clashes needs no decision: run it with the defaults.
	const {data: destListing, isFetchedAfterMount} = useLibraryQuery(
		{
			type: 'files.directory_listing',
			input: {
				path: props.destination,
				limit: null,
				include_hidden: true,
				sort_by: 'name',
				folders_first: false
			}
		},
		// A cached listing can predate the last paste; decide on a fresh one.
		{enabled: !!props.confirmOnlyOnConflict, refetchOnMount: 'always'}
	);
	// The same transfer as root, for items the user could not read or write.
	const localSources = props.sources.flatMap((source) =>
		'Physical' in source && undo.isLocalPath(source) ? [source.Physical.path] : []
	);
	const adminTransfer =
		'Physical' in props.destination &&
		undo.isLocalPath(props.destination) &&
		localSources.length === props.sources.length
			? {
					type: 'transfer' as const,
					sources: localSources,
					destination: props.destination.Physical.path,
					move_files: operation === 'move'
				}
			: null;
	const retryAsAdmin = async () => {
		if (!adminTransfer || (phase.type !== 'outcome' && phase.type !== 'error')) return;
		const cancelled = () => {
			const previous = phase.type === 'outcome' ? phase.outcome : null;
			const message = phase.type === 'error' ? phase.message : phase.outcome.message;
			setPhase({
				type: 'outcome',
				outcome: {
					status: 'cancelled',
					message: t('common:admin.cancelled'),
					details: previous?.details.length ? previous.details : [message],
					done: previous?.done ?? 0,
					failed: previous?.failed ?? 0,
					skipped: previous?.skipped ?? 0
				}
			});
		};
		if (await adminRetry.runAsAdmin(adminTransfer, cancelled)) {
			dialogManager.setState(props.id, {open: false});
			props.onComplete?.();
		}
	};
	const adminRetryButton = (problems: string[]) =>
		adminTransfer && problems.some(adminRetry.canRetry) ? (
			<Button variant="outline" size="sm" className="self-start" onClick={() => void retryAsAdmin()}>
				{t('fileOperation.retryAsAdmin')}
			</Button>
		) : null;

	const submitting = useRef(false);
	const submitRef = useRef<(() => Promise<void>) | null>(null);
	const autoStarted = useRef(false);
	useEffect(() => {
		if (
			!props.confirmOnlyOnConflict ||
			!destListing ||
			!isFetchedAfterMount ||
			autoStarted.current
		)
			return;
		const existing = new Set(destListing.files.map((f) => baseName(f.wing_path)));
		const clash = props.sources.some((source) => existing.has(baseName(source)));
		// A copy into the sources' own folder needs no decision either: it keeps both.
		if (!clash || (ownFolder && operation === 'copy')) {
			autoStarted.current = true;
			void submitRef.current?.();
		}
	}, [destListing, isFetchedAfterMount, props.confirmOnlyOnConflict, props.sources, ownFolder, operation]);

	// Auto-close if invalid operation (must be in useEffect to avoid render loop)
	useEffect(() => {
		if (hasSameSourceDest) {
			dialogManager.setState(props.id, {open: false});
		}
	}, [hasSameSourceDest, props.id]);

	if (hasSameSourceDest) {
		return null;
	}

	const handleSubmit = async () => {
		if (submitting.current) return;
		submitting.current = true;
		try {
			await props.validateDrop?.();
			if (props.validateDrop && !dialogManager.getState(props.id)?.open) return;
			autoStarted.current = true;
			setPhase({type: 'executing'});
			// Execute with the user's chosen operation and conflict resolution
			// The mutation only queues the job; wait for it to finish so the
			// listing refresh below actually sees the new files on disk.
			const {receipt, result} = await waitForJob(() =>
				copyFiles.mutateAsync({
					sources: {paths: props.sources},
					destination: props.destination,
					overwrite: conflictResolution === 'Overwrite',
					verify_checksum: !!props.validateDrop,
					preserve_timestamps: true,
					move_files: operation === 'move',
					copy_method: 'Auto',
					on_conflict: conflictResolution
				})
			);
			refetchListings();

			const outcome = summarizeFileOperation(operation, result);
			// The job journals what it changed, so the core can reverse a copy,
			// an overwrite or a move, and skips whatever changed since.
			if (['success', 'partial', 'resultLost'].includes(outcome.status)) {
				undo.recordJournaled(operation, receipt.id);
			}

			if (outcome.status !== 'success') {
				// The clipboard keeps a cut until every item arrived, so the
				// user can paste again to retry the ones that failed.
				setPhase({type: 'outcome', outcome});
				return;
			}

			dialogManager.setState(props.id, {open: false});
			props.onComplete?.();
		} catch (error) {
			setPhase({
				type: 'error',
				message:
					error instanceof Error ? error.message : 'Operation failed'
			});
		} finally {
			submitting.current = false;
			props.onSettled?.();
		}
	};
	submitRef.current = handleSubmit;

	const handleCancel = () => {
		dialogManager.setState(props.id, {open: false});
	};

	// Keyboard shortcuts
	useEffect(() => {
		if (phase.type !== 'form') return;

		const handleKeyDown = (e: KeyboardEvent) => {
			// Enter - Submit
			if (e.key === 'Enter' && !e.shiftKey) {
				e.preventDefault();
				handleSubmit();
				return;
			}

			// Only handle other shortcuts if not typing in an input
			if ((e.target as HTMLElement)?.tagName === 'INPUT') return;

			// ⌘1 / Ctrl+1 - Copy mode
			if ((e.metaKey || e.ctrlKey) && e.key === '1') {
				e.preventDefault();
				e.stopPropagation();
				setOperation('copy');
			}
			// ⌘2 / Ctrl+2 - Move mode
			if ((e.metaKey || e.ctrlKey) && e.key === '2') {
				e.preventDefault();
				e.stopPropagation();
				setOperation('move');
			}
			// S - Skip
			if (e.key === 's' && !e.metaKey && !e.ctrlKey) {
				e.preventDefault();
				setConflictResolution('Skip');
			}
			// K - Keep both
			if (e.key === 'k' && !e.metaKey && !e.ctrlKey) {
				e.preventDefault();
				setConflictResolution('AutoModifyName');
			}
			// O - Overwrite
			if (e.key === 'o' && !e.metaKey && !e.ctrlKey) {
				e.preventDefault();
				setConflictResolution('Overwrite');
			}
		};

		window.addEventListener('keydown', handleKeyDown);
		return () => window.removeEventListener('keydown', handleKeyDown);
	}, [phase.type, operation, conflictResolution]);

	// Executing state
	if (phase.type === 'executing') {
		return (
			<Dialog
				dialog={dialog}
				form={form}
title={operation === 'copy' ? t("fileOperation.copyingFiles") : t("fileOperation.movingFiles")}
				icon={<Files size={20} weight="bold" />}
				hideButtons
			>
				<div className="space-y-3 py-6">
					<div className="flex items-center justify-center gap-3">
						<CircleNotch
							className="text-link size-6 animate-spin"
							weight="bold"
						/>
						<span className="text-ink text-sm">
{operation === 'copy'
? t("fileOperation.copyingFilesProgress")
: t("fileOperation.movingFilesProgress")}
						</span>
					</div>
				</div>
			</Dialog>
		);
	}

	if (phase.type === 'outcome') {
		const {outcome} = phase;
		const isError = outcome.status === 'failed';
		const title =
			outcome.status === 'partial'
? t("fileOperation.finishedWithProblems")
				: outcome.status === 'cancelled'
? t("fileOperation.cancelled")
					: outcome.status === 'running'
? t("fileOperation.stillRunning")
						: outcome.status === 'resultLost'
? t("fileOperation.resultLost")
: t("fileOperation.failed");
		return (
			<Dialog
				dialog={dialog}
				form={form}
				title={title}
				icon={
					<Warning
						size={20}
						weight="fill"
						className={isError ? 'text-status-error' : 'text-status-warning'}
					/>
				}
ctaLabel={t("common.close")}
				onCancelled={false}
				onSubmit={form.handleSubmit(handleCancel)}
			>
				<div className="flex flex-col gap-3 py-4">
					<p className="text-ink text-sm" role="status">
						{outcome.message}
					</p>
					{outcome.details.length > 0 && (
						<ul className="border-app-line bg-app-box text-ink-dull max-h-40 space-y-1 overflow-y-auto rounded-md border p-2 text-xs">
							{outcome.details.map((detail) => (
								<li key={detail} className="break-all">
									{detail}
								</li>
							))}
						</ul>
					)}
					{outcome.failed > outcome.details.length && (
						<p className="text-ink-faint text-xs">
							{t("fileOperation.failureDetailsHint")}
						</p>
					)}
					{adminRetryButton([outcome.message, ...outcome.details])}
				</div>
			</Dialog>
		);
	}

	// Error state
	if (phase.type === 'error') {
		return (
			<Dialog
				dialog={dialog}
				form={form}
title={t("fileOperation.failed")}
				icon={
					<Warning size={20} weight="fill" className="text-status-error" />
				}
ctaLabel={t("common.close")}
				// The call to action already closes; a cancel button showed a second "Close".
				onCancelled={false}
				onSubmit={form.handleSubmit(handleCancel)}
			>
				<div className="flex flex-col gap-4 py-4">
					<div className="flex items-start gap-2 rounded-md border border-status-error/30 bg-status-error/10 p-3">
						<Warning
							className="mt-0.5 size-5 text-status-error"
							weight="fill"
						/>
						<div className="flex-1">
							<div className="text-ink mb-1 text-sm font-medium">
								{t("common.error")}
							</div>
							<div className="text-ink-dull text-xs">
								{phase.message}
							</div>
						</div>
					</div>
					{adminRetryButton([phase.message])}
				</div>
			</Dialog>
		);
	}

	const sourceCount = props.sources.length;

	// Form state - let user choose operation and conflict resolution
	return (
		<Dialog
			dialog={dialog}
			form={form}
title={t("fileOperation.title")}
			icon={<Files size={20} weight="bold" />}
			ctaLabel={operation === 'copy' ? 'Copy' : 'Move'}
			onSubmit={form.handleSubmit(handleSubmit)}
			onCancelled={handleCancel}
			formClassName="!min-w-[400px] !max-w-[400px]"
		>
			<div className="space-y-5 py-2">
				{/* Source → Destination visual */}
				<div className="flex items-center gap-4">
					{/* Source */}
					<div className="flex min-w-0 flex-1 flex-col items-center gap-2">
						{sourceFiles.length > 0 ? (
							<>
								{sourceFiles.length === 1 ? (
									<File.Thumb
										file={sourceFiles[0]}
										size={80}
									/>
								) : (
									<FileStack files={sourceFiles} size={80} />
								)}
								<div className="w-full text-center">
									<div className="text-ink-dull mb-0.5 text-xs">
										{t("fileOperation.source")}
									</div>
									{sourceFiles.length === 1 ? (
										<div className="text-ink w-full truncate text-sm font-medium">
											{sourceFiles[0].name}
										</div>
									) : (
										<div className="text-ink text-sm font-medium">
											{t("fileOperation.itemCount", { count: sourceCount })}
										</div>
									)}
								</div>
							</>
						) : (
							<>
								<Files
									className="text-symbol size-20"
									weight="fill"
								/>
								<div className="text-center">
									<div className="text-ink-dull mb-0.5 text-xs">
										{t("fileOperation.source")}
									</div>
									<div className="text-ink text-sm font-medium">
										{t("fileOperation.itemCount", { count: sourceCount })}
									</div>
								</div>
							</>
						)}
					</div>

					{/* Arrow */}
					<div className="flex-shrink-0">
						<ArrowRight
							className="text-link size-6"
							weight="bold"
						/>
					</div>

					{/* Destination */}
					<div className="flex min-w-0 flex-1 flex-col items-center gap-2">
						{destFile ? (
							<>
								<File.Thumb file={destFile} size={80} />
								<div className="w-full text-center">
									<div className="text-ink-dull mb-0.5 text-xs">
										{t("fileOperation.destination")}
									</div>
									<div className="text-ink w-full truncate text-sm font-medium">
										{destFile.name}
									</div>
								</div>
							</>
						) : (
							<>
								<FolderOpen
									className="text-link size-20"
									weight="fill"
								/>
								<div className="text-center">
									<div className="text-ink-dull mb-0.5 text-xs">
										{t("fileOperation.destination")}
									</div>
									<div className="text-ink max-w-full truncate text-sm font-medium">
										{getFileName(props.destination)}
									</div>
								</div>
							</>
						)}
					</div>
				</div>

				<PlanSummary
					operation={operation}
					sources={props.sources}
					destination={props.destination}
					conflictResolution={conflictResolution}
				/>

				{/* Operation type selection */}
				<div className="space-y-2">
					<div className="text-ink-dull mb-2 text-xs font-medium">
						{t("fileOperation.operationLabel")}
					</div>
					<div className="flex gap-2">
						<button
							type="button"
							onClick={() => setOperation('copy')}
							className={`flex flex-1 items-center justify-center gap-2 rounded-md px-3 py-2 text-sm font-medium transition-colors ${
								operation === 'copy'
									? 'bg-accent text-accent-ink'
									: 'bg-app-box text-ink hover:bg-app-hover'
							}`}
						>
							<CopyIcon className="size-4" weight="bold" />
							{t("fileOperation.copy")}
							<span className="text-xs">{modeShortcut('1')}</span>
						</button>
						<button
							type="button"
							onClick={() => setOperation('move')}
							className={`flex flex-1 items-center justify-center gap-2 rounded-md px-3 py-2 text-sm font-medium transition-colors ${
								operation === 'move'
									? 'bg-accent text-accent-ink'
									: 'bg-app-box text-ink hover:bg-app-hover'
							}`}
						>
							<ArrowsLeftRight className="size-4" weight="bold" />
							{t("fileOperation.move")}
							<span className="text-xs">{modeShortcut('2')}</span>
						</button>
					</div>
				</div>

				{/* Conflict resolution options */}
				<div className="space-y-2">
					<div className="text-ink-dull mb-2 text-xs font-medium">
						{t("fileOperation.conflictsPrompt")}
					</div>
					<div className="space-y-1">
						{[
							{
								value: 'Skip',
								label: t("fileOperation.skipExisting"),
								key: 'S'
							},
							{
								value: 'AutoModifyName',
								label: t("fileOperation.keepBoth"),
								key: 'K'
							},
							{
								value: 'Overwrite',
								label: t("fileOperation.overwriteExisting"),
								key: 'O'
							}
						].map((option) => (
							<label
								key={option.value}
								className="hover:bg-app-hover flex cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-2 transition-colors"
							>
								<div className="flex items-center gap-2">
									<input
										type="radio"
										name="conflict-resolution"
										value={option.value}
										checked={
											conflictResolution === option.value
										}
										onChange={() =>
											setConflictResolution(
												option.value as ConflictResolution
											)
										}
										className="accent-accent size-4 cursor-pointer"
									/>
									<span className="text-ink text-sm">
										{option.label}
									</span>
								</div>
								<span className="text-ink-faint text-xs font-medium">
									{option.key}
								</span>
							</label>
						))}
					</div>
				</div>
			</div>
		</Dialog>
	);
}

/**
 * What the job will do, from the daemon's read-only preflight: how many files
 * and bytes, and what the chosen conflict policy does to items already there.
 */
function PlanSummary(props: {
	operation: 'copy' | 'move';
	sources: WingPath[];
	destination: WingPath;
	conflictResolution: ConflictResolution;
}) {
	const {t} = useTranslation('dialogs');
	const {data: plan} = useLibraryQuery({
		type: 'files.preflight',
		input: {
			operation: props.operation === 'copy' ? 'Copy' : 'Move',
			sources: props.sources,
			destination: props.destination,
			on_conflict: props.conflictResolution
		}
	});
	if (!plan) return null;

	const count = (kind: string) =>
		plan.items.filter((item) => item.decision?.kind === kind).length;
	const effects = [
		[count('Skip'), 'planSkipped'],
		[count('Rename'), 'planRenamed'],
		[count('Overwrite'), 'planOverwritten']
	] as const;

	return (
		<div className="bg-app-box/60 space-y-1 rounded-md px-3 py-2 text-xs">
			<div className="text-ink">
				{t('fileOperation.planTotals', {
					count: plan.files,
					size: formatBytes(plan.bytes)
				})}
				{plan.truncated && ` ${t('fileOperation.planTruncated')}`}
			</div>
			{plan.conflicts > 0 && (
				<div className="text-ink-dull">
					{t('fileOperation.planConflicts', {count: plan.conflicts})}{' '}
					{effects
						.filter(([n]) => n > 0)
						.map(([n, key]) => t(`fileOperation.${key}`, {count: n}))
						.join(', ')}
				</div>
			)}
		</div>
	);
}

// Utility functions
function getFileName(path: WingPath): string {
	if (!path || typeof path !== 'object') {
		return i18n.t("dialogs:fileOperation.unknownPath");
	}

	if ('Physical' in path && path.Physical) {
		const pathStr = path.Physical.path || '';
		const parts = pathStr.split('/');
		return parts[parts.length - 1] || pathStr;
	}

	if ('Cloud' in path && path.Cloud) {
		const pathStr = path.Cloud.path || '';
		const parts = pathStr.split('/');
		return parts[parts.length - 1] || pathStr;
	}

	return i18n.t("dialogs:fileOperation.unknownPath");
}
