import {Switch} from '../../Settings/components';
import {uiLocale, useTranslation} from '../../i18n';
import {useWingdropTrust} from './useWingdropTrust';

function since(date: string | null | undefined) {
	const time = date ? new Date(date) : null;
	return time && !Number.isNaN(time.getTime())
		? time.toLocaleDateString(uiLocale(), {dateStyle: 'medium'})
		: null;
}

/** One switch per paired device: save its files without asking, or ask each time. */
export function TrustedDevices() {
	const {t} = useTranslation('dialogs');
	const {peers, isLoading, error, refetch, receiving, acceptsAll, saving, setTrusted} = useWingdropTrust();

	if (!peers) {
		return isLoading ? (
			<p role="status" className="text-ink-dull px-4 py-3 text-sm">{t('wingdrop.trust.loading')}</p>
		) : (
			<div className="px-4 py-3 text-sm">
				<p role="alert" className="text-ink-dull">
					{t('wingdrop.trust.loadFailed', {error: error instanceof Error ? error.message : String(error)})}
				</p>
				<button
					type="button"
					className="text-accent focus-visible:ring-accent mt-1 rounded underline outline-none focus-visible:ring-2"
					onClick={() => void refetch()}
				>
					{t('wingdrop.trust.retry')}
				</button>
			</div>
		);
	}
	if (peers.length === 0) {
		return <p className="text-ink-dull px-4 py-3 text-sm">{t('wingdrop.trust.empty')}</p>;
	}

	const overridden = !receiving || acceptsAll;
	return (
		<>
			{overridden && (
				<p role="note" className="text-status-warning px-4 py-3 text-xs leading-relaxed">
					{t(receiving ? 'wingdrop.trust.acceptsAll' : 'wingdrop.trust.notReceiving')}
				</p>
			)}
			<ul className="divide-app-line divide-y">
				{peers.map((peer) => {
					const date = since(peer.auto_accept_since);
					return (
						<li key={peer.device_id} className="flex items-center gap-3 px-4 py-3">
							<div className="min-w-0 flex-1">
								<p className="text-ink truncate text-sm font-medium" title={peer.device_name}>
									{peer.device_name}
								</p>
								<p className="text-ink-dull mt-0.5 text-xs">
									{!peer.auto_accept
										? t('wingdrop.trust.asks')
										: date
											? t('wingdrop.trust.automaticSince', {date})
											: t('wingdrop.trust.automatic')}
								</p>
							</div>
							<Switch
								label={t('wingdrop.trust.switch', {name: peer.device_name})}
								checked={peer.auto_accept}
								// A trusted device can be revoked even while the switch has no effect.
								disabled={saving !== null || (overridden && !peer.auto_accept)}
								onChange={(value) => void setTrusted(peer, value)}
							/>
						</li>
					);
				})}
			</ul>
		</>
	);
}
