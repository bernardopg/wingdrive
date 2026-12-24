import {CheckCircle, DownloadSimple, FolderOpen, PauseCircle, XCircle} from '@phosphor-icons/react';
import {toast} from '@wingdrive/primitives';
import type {WingdropIncoming} from '@wingdrive/ts-client';

import {usePlatform} from '../../contexts/PlatformContext';
import {useCoreMutation} from '../../contexts/WingDriveContext';
import {useTranslation} from '../../i18n';
import {formatBytes} from '../../routes/explorer/utils';
import {reviewOffer} from './WingdropOffers';
import {useIncomingDrops, useTimeLeft} from './useDrops';
import {cancelReason} from './wingdropErrors';

/** Ended drops shown below the ones still arriving. */
const RECENT = 3;

function TimeLeft({until}: {until: string}) {
	const {t} = useTranslation('dialogs');
	return <> · {t('wingdrop.timeLeft', {time: useTimeLeft(until)})}</>;
}

/** Files arriving from paired devices, and how the last ones ended. */
export function IncomingDrops() {
	const {t} = useTranslation('dialogs');
	const platform = usePlatform();
	const cancel = useCoreMutation('network.wingdrop.cancel');
	const {data, refetch} = useIncomingDrops();

	const pending = data?.filter((drop) => drop.state === 'pending') ?? [];
	const receiving = data?.filter((drop) => drop.state === 'receiving' || drop.state === 'paused') ?? [];
	const ended = (data ?? [])
		.filter((drop) => drop.state === 'completed' || drop.state === 'cancelled' || drop.state === 'expired')
		.slice(0, RECENT);
	if (pending.length + receiving.length + ended.length === 0) return null;

	const stop = async (drop: WingdropIncoming) => {
		try {
			await cancel.mutateAsync({drop_id: drop.offer.id});
			await refetch();
		} catch (error) {
			toast.error(t('wingdrop.stopFailed', {error: error instanceof Error ? error.message : String(error)}));
		}
	};
	const summary = (drop: WingdropIncoming) => {
		const count = Number(drop.offer.file_count);
		const total = Number(drop.offer.total_bytes);
		if (drop.state === 'receiving' || drop.state === 'paused') {
			const received = t('wingdrop.receivedOf', {done: formatBytes(Number(drop.received_bytes)), total: formatBytes(total)});
			return drop.state === 'paused' ? t('wingdrop.receivedPaused', {received}) : received;
		}
		if (drop.state === 'pending' || drop.state === 'completed') return t('wingdrop.summary', {count, size: formatBytes(total)});
		if (drop.state === 'expired') return t('wingdrop.notAnswered');
		const reason = cancelReason(drop.cause, drop.reason);
		return reason ? t('wingdrop.stoppedReason', {reason}) : t('wingdrop.stopped');
	};

	return (
		<section className="border-app-line bg-app-box rounded-xl border p-4" aria-label={t('wingdrop.incoming')}>
			<h2 className="text-ink-dull mb-2 text-xs font-semibold">{t('wingdrop.incoming')}</h2>
			<ul className="space-y-3">
				{[...pending, ...receiving, ...ended].map((drop) => {
					const active = drop.state === 'receiving' || drop.state === 'paused';
					const Icon = drop.state === 'paused' ? PauseCircle : active || drop.state === 'pending' ? DownloadSimple : drop.state === 'completed' ? CheckCircle : XCircle;
					const total = Number(drop.offer.total_bytes);
					const percent = total > 0 ? Math.min(100, Math.round((Number(drop.received_bytes) / total) * 100)) : 0;
					const [first] = drop.destinations;
					return (
						<li key={drop.offer.id} className="flex items-center gap-3">
							<Icon className="text-ink-dull size-5 shrink-0" />
							<div className="min-w-0 flex-1">
								<p className="truncate text-sm font-medium">{drop.offer.from_device_name}</p>
								<p className="text-ink-dull truncate text-xs" title={summary(drop)}>
									{summary(drop)}
									{drop.state === 'pending' && <TimeLeft until={drop.offer.expires_at} />}
								</p>
								{active && (
									<div
										role="progressbar"
										aria-label={t('wingdrop.receivingFrom', {name: drop.offer.from_device_name})}
										aria-valuemin={0}
										aria-valuemax={100}
										aria-valuenow={percent}
										className="bg-app-line/50 mt-1.5 h-1 overflow-hidden rounded-full"
									>
										<div className="bg-accent h-full" style={{width: `${percent}%`}} />
									</div>
								)}
							</div>
							{drop.state === 'pending' ? (
								<button
									type="button"
									onClick={() => reviewOffer(drop.offer)}
									className="border-app-line hover:bg-app-hover rounded-lg border px-3 py-1.5 text-xs font-medium"
								>
									{t('wingdrop.review')}
								</button>
							) : active ? (
								<button
									type="button"
									disabled={cancel.isPending}
									onClick={() => void stop(drop)}
									className="border-app-line hover:bg-app-hover rounded-lg border px-3 py-1.5 text-xs font-medium disabled:opacity-50"
								>
									{t('wingdrop.stop')}
								</button>
							) : (
								drop.state === 'completed' &&
								first &&
								platform.revealFile && (
									<button
										type="button"
										aria-label={t('wingdrop.showInFolder')}
										title={t('wingdrop.showInFolder')}
										onClick={() => void platform.revealFile?.(first)}
										className="hover:bg-app-hover text-ink-dull rounded-lg p-2"
									>
										<FolderOpen size={16} />
									</button>
								)
							)}
						</li>
					);
				})}
			</ul>
		</section>
	);
}
