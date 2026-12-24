import {DownloadSimple, PauseCircle} from '@phosphor-icons/react';
import {toast} from '@wingdrive/primitives';
import type {WingdropIncoming} from '@wingdrive/ts-client';

import {useCoreMutation} from '../../contexts/WingDriveContext';
import {useTranslation} from '../../i18n';
import {formatBytes} from '../../routes/explorer/utils';
import {reviewOffer} from './WingdropOffers';
import {useIncomingDrops, useTimeLeft} from './useDrops';

function TimeLeft({until}: {until: string}) {
	const {t} = useTranslation('dialogs');
	return <> · {t('wingdrop.timeLeft', {time: useTimeLeft(until)})}</>;
}

/** Files that wait for an answer or arrive. The ones that ended are in the history. */
export function IncomingDrops() {
	const {t} = useTranslation('dialogs');
	const cancel = useCoreMutation('network.wingdrop.cancel');
	const {data, refetch} = useIncomingDrops();

	const pending = data?.filter((drop) => drop.state === 'pending') ?? [];
	const receiving = data?.filter((drop) => drop.state === 'receiving' || drop.state === 'paused') ?? [];
	if (pending.length + receiving.length === 0) return null;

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
		return t('wingdrop.summary', {count, size: formatBytes(total)});
	};

	return (
		<section className="border-app-line bg-app-box rounded-xl border p-4" aria-label={t('wingdrop.incoming')}>
			<h2 className="text-ink-dull mb-2 text-xs font-semibold">{t('wingdrop.incoming')}</h2>
			<ul className="space-y-3">
				{[...pending, ...receiving].map((drop) => {
					const active = drop.state !== 'pending';
					const Icon = drop.state === 'paused' ? PauseCircle : DownloadSimple;
					const total = Number(drop.offer.total_bytes);
					const percent = total > 0 ? Math.min(100, Math.round((Number(drop.received_bytes) / total) * 100)) : 0;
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
							) : (
								<button
									type="button"
									disabled={cancel.isPending}
									onClick={() => void stop(drop)}
									className="border-app-line hover:bg-app-hover rounded-lg border px-3 py-1.5 text-xs font-medium disabled:opacity-50"
								>
									{t('wingdrop.stop')}
								</button>
							)}
						</li>
					);
				})}
			</ul>
		</section>
	);
}
