import {HardDrive} from '@phosphor-icons/react';
import {Dialog, dialogManager, toast, useDialog, type UseDialogProps} from '@wingdrive/primitives';
import type {Comparison, Difference, DiskSummary, ReplacedDisk} from '@wingdrive/ts-client';
import clsx from 'clsx';
import {useEffect, useState} from 'react';
import {useForm} from 'react-hook-form';

import {useLibraryMutation, useWingDriveClient} from '../../contexts/WingDriveContext';
import {uiLocale, useTranslation} from '../../i18n';
import {formatBytes} from '../../routes/explorer/utils';

/** Differences listed by name. The rest is counted. */
const MAX_LISTED = 200;

/** Asks whether a disk took the place of another one, after showing what it has of the index. */
export function openAcceptDiskDialog(disk: ReplacedDisk) {
	return dialogManager.create((props: UseDialogProps) => <AcceptDiskDialog {...props} disk={disk} />);
}

interface Progress {
	entries: number;
	same: number;
	differences: Difference[];
	isComplete: boolean;
	error?: string;
}

/** Compares part after part. Each is one short request, so closing the dialog ends it. */
function useComparison(disk: ReplacedDisk): Progress {
	const client = useWingDriveClient();
	const [progress, setProgress] = useState<Progress>({
		entries: 0,
		same: 0,
		differences: [],
		isComplete: false
	});
	useEffect(() => {
		let isOpen = true;
		const run = async () => {
			let after: number | null = null;
			do {
				const part: Comparison = await client.execute('query:locations.compare_disk', {
					locations: disk.locations.map((location) => location.id),
					new_disk: disk.new_disk,
					after
				});
				if (!isOpen) return;
				after = part.next ?? null;
				setProgress((before) => ({
					entries: before.entries + part.entries,
					same: before.same + part.same_files,
					differences: [...before.differences, ...part.differences],
					isComplete: part.next == null
				}));
			} while (after !== null);
		};
		run().catch((error: unknown) => {
			if (isOpen) setProgress((before) => ({...before, error: String(error)}));
		});
		return () => {
			isOpen = false;
		};
	}, [client, disk]);
	return progress;
}

function DiskName({label, disk}: {label: string; disk?: DiskSummary | null}) {
	const {t} = useTranslation('dialogs');
	return (
		<div className="border-app-line bg-app-box min-w-0 flex-1 rounded-md border p-2">
			<p className="text-ink-dull text-xs">{label}</p>
			<p className="text-ink truncate">{disk?.name ?? t('acceptDisk.unknownDisk')}</p>
			{disk?.total_capacity != null && (
				<p className="text-ink-dull text-xs tabular-nums">{formatBytes(disk.total_capacity)}</p>
			)}
		</div>
	);
}

function AcceptDiskDialog({disk, ...props}: UseDialogProps & {disk: ReplacedDisk}) {
	const {t} = useTranslation('dialogs');
	const dialog = useDialog(props);
	const form = useForm();
	const accept = useLibraryMutation('locations.accept_disk');
	const {entries, same, differences, isComplete, error} = useComparison(disk);
	const number = (value: number) => value.toLocaleString(uiLocale());
	const hasNothing = isComplete && same === 0 && differences.length > 0;

	const save = async () => {
		try {
			const {unscanned} = await accept.mutateAsync({
				locations: disk.locations.map((location) => location.id),
				new_disk: disk.new_disk
			});
			if (unscanned.length > 0) {
				const names = disk.locations
					.filter((location) => unscanned.includes(location.id))
					.map((location) => location.name);
				toast.warning(t('acceptDisk.unscanned', {names: names.join(', ')}));
			} else {
				toast.success(t('acceptDisk.done'));
			}
			dialogManager.setState(props.id, {open: false});
		} catch (reason) {
			toast.error(t('acceptDisk.failed', {error: String(reason)}));
		}
	};

	return (
		<Dialog
			dialog={dialog}
			form={form}
			title={t('acceptDisk.title')}
			icon={<HardDrive size={20} />}
			ctaLabel={t('acceptDisk.confirm')}
			ctaDanger={differences.length > 0}
			submitDisabled={!isComplete || accept.isPending}
			closeLabel={t('common.cancel')}
			onSubmit={form.handleSubmit(save)}
			formClassName="!max-w-[min(560px,94vw)]"
		>
			<div className="text-ink-dull space-y-3 text-sm leading-relaxed">
				<p>{t('acceptDisk.intro', {path: disk.mount_point})}</p>
				<div className="flex gap-2">
					<DiskName label={t('acceptDisk.before')} disk={disk.old} />
					<DiskName label={t('acceptDisk.now')} disk={disk.new} />
				</div>
				<div>
					<p>{t('acceptDisk.locations', {count: disk.locations.length})}</p>
					<ul className="text-ink max-h-24 overflow-y-auto pl-3">
						{disk.locations.map((location) => (
							<li key={location.id} className="truncate" title={location.path}>
								{location.name}
							</li>
						))}
					</ul>
				</div>
				<div role="status" className="space-y-2">
					{error ? (
						<p className="text-status-error">{t('acceptDisk.compareFailed', {error})}</p>
					) : !isComplete ? (
						<>
							<p>{t('acceptDisk.comparing', {done: number(entries), total: number(disk.entry_count)})}</p>
							<progress
								className="accent-accent h-1.5 w-full"
								max={Math.max(disk.entry_count, 1)}
								value={entries}
							/>
						</>
					) : (
						<>
							<p className="text-ink">
								{t('acceptDisk.same', {count: same, formatted: number(same)})}
							</p>
							{hasNothing && <p className="text-status-error">{t('acceptDisk.nothing')}</p>}
						</>
					)}
				</div>
				{differences.length > 0 && (
					<div>
						<p className="text-ink">
							{t('acceptDisk.differences', {
								count: differences.length,
								formatted: number(differences.length)
							})}
						</p>
						<ul className="border-app-line bg-app-box mt-1 max-h-40 overflow-y-auto rounded-md border p-2 text-xs">
							{differences.slice(0, MAX_LISTED).map((difference) => (
								<li key={difference.path} className="flex gap-2 py-0.5">
									<span
										className={clsx(
											'w-24 shrink-0',
											difference.kind === 'missing' && 'text-status-error'
										)}
									>
										{t(`acceptDisk.kind.${difference.kind}`)}
									</span>
									<bdi className="text-ink min-w-0 break-all">{difference.path}</bdi>
								</li>
							))}
						</ul>
						{differences.length > MAX_LISTED && (
							<p className="text-xs">
								{t('acceptDisk.more', {
									count: differences.length - MAX_LISTED,
									formatted: number(differences.length - MAX_LISTED)
								})}
							</p>
						)}
					</div>
				)}
				<p>{t('acceptDisk.effect')}</p>
			</div>
		</Dialog>
	);
}
