import {PaperPlaneTilt} from '@phosphor-icons/react';
import {Dialog, dialogManager, RadixCheckbox, toast, useDialog, type UseDialogProps} from '@wingdrive/primitives';
import type {Event, WingdropOffer} from '@wingdrive/ts-client';
import {useEffect, useRef, useState} from 'react';
import {useForm} from 'react-hook-form';

import {usePlatform} from '../../contexts/PlatformContext';
import {useCoreMutation, useWingDriveClient} from '../../contexts/WingDriveContext';
import {useAnnounce} from '../../hooks/useNotificationSettings';
import {useTranslation} from '../../i18n';
import {formatBytes} from '../../routes/explorer/utils';
import {useIncomingDrops} from './useDrops';
import {TrustWarning, useWingdropTrust} from './useWingdropTrust';
import {useReviewSendersNotice} from './useReviewSendersNotice';
import {cancelReason} from './wingdropErrors';

/** Drops answered or ended elsewhere; their prompt closes without declining. */
const settled = new Set<string>();
function markSettled(id: string) {
	settled.add(id);
	if (settled.size > 256) settled.delete(settled.values().next().value!);
}
/** Closes the open prompt of a drop. */
const closers = new Map<string, () => void>();

export function reviewOffer(offer: WingdropOffer) {
	if (settled.has(offer.id) || closers.has(offer.id) || offer.auto_accepted) return;
	void dialogManager.create((props: UseDialogProps) => (
		<WingdropOfferDialog {...props} offer={offer} />
	));
}

/**
 * Shows a prompt for every Wingdrop offer this device receives, and one toast
 * per accepted drop that follows it to its end. Offers from a device you trust
 * arrive accepted and only show the toast. Mounted once, next to the app shell.
 */
export function WingdropOffers() {
	const {t} = useTranslation('dialogs');
	const client = useWingDriveClient();
	const platform = usePlatform();
	const announce = useAnnounce();
	useReviewSendersNotice();
	const [poll, setPoll] = useState(false);
	const incoming = useIncomingDrops({poll});
	const shown = useRef(new Set<string>());
	const known = useRef(new Map<string, WingdropOffer>());

	const cancel = useCoreMutation('network.wingdrop.cancel');
	const toastId = (dropId: string) => `wingdrop-${dropId}`;

	const stop = async (dropId: string) => {
		try {
			await cancel.mutateAsync({drop_id: dropId});
		} catch (error) {
			toast.error(t('wingdrop.stopFailed', {error: error instanceof Error ? error.message : String(error)}));
		}
	};
	const showReceiving = (offer: WingdropOffer) => {
		toast.info(
			t(offer.auto_accepted ? 'wingdrop.receivingTrusted' : 'wingdrop.receiving', {
				count: Number(offer.file_count),
				name: offer.from_device_name
			}),
			{
				id: toastId(offer.id),
				duration: 8000,
				action: {label: t('wingdrop.stop'), onClick: () => void stop(offer.id)}
			}
		);
	};

	const open = (offer: WingdropOffer) => {
		if (settled.has(offer.id)) return;
		known.current.set(offer.id, offer);
		if (offer.auto_accepted) return showReceiving(offer);
		if (shown.current.has(offer.id)) return;
		shown.current.add(offer.id);
		reviewOffer(offer);
	};

	// Drops that started before this window opened.
	useEffect(() => {
		incoming.data?.forEach((drop) => {
			if (drop.state === 'pending') open(drop.offer);
			else if (drop.state === 'receiving' || drop.state === 'paused') known.current.set(drop.offer.id, drop.offer);
		});
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [incoming.data]);

	useEffect(() => {
		if (!client) return;
		let unsubscribe: (() => void) | undefined;
		let cancelled = false;

		const close = (dropId: string) => {
			markSettled(dropId);
			closers.get(dropId)?.();
		};

		const handle = (event: Event) => {
			if (typeof event !== 'object') return;
			if ('WingdropOffered' in event) {
				const {offer} = event.WingdropOffered;
				open(offer);
				// An accepted offer announces itself when its files are here.
				if (!offer.auto_accepted) {
					announce('wingdrop', `offer-${offer.id}`, {
						title: t('wingdrop.title', {name: offer.from_device_name}),
						body: t('wingdrop.summary', {
							count: Number(offer.file_count),
							size: formatBytes(Number(offer.total_bytes))
						}),
						kind: 'info',
						openLabel: t('jobs.notificationOpen')
					});
				}
				return;
			}
			if (!('WingdropUpdated' in event)) return;
			const {drop_id, status} = event.WingdropUpdated;
			const offer = known.current.get(drop_id);
			const from = offer?.from_device_name ?? '';
			// Shown in the lists; the drop goes on.
			if (status.status === 'paused' || status.status === 'resumed') return;
			if (status.status !== 'accepted') {
				known.current.delete(drop_id);
				shown.current.delete(drop_id);
			}
			switch (status.status) {
				case 'accepted':
					close(drop_id);
					if (offer && !offer.auto_accepted) showReceiving(offer);
					break;
				case 'declined':
					close(drop_id);
					break;
				case 'expired':
					close(drop_id);
					toast.info(t('wingdrop.expired', {name: from}));
					break;
				case 'cancelled': {
					close(drop_id);
					const reason = cancelReason(status.cause, status.reason);
					toast.info(
						reason
							? t('wingdrop.cancelledReason', {name: from, reason})
							: t('wingdrop.cancelled', {name: from}),
						{id: toastId(drop_id), duration: 6000}
					);
					break;
				}
				case 'completed': {
					close(drop_id);
					const [first] = status.paths;
					const received = t('wingdrop.received', {
						count: offer?.file_count ?? status.paths.length,
						name: from
					});
					announce('wingdrop', `received-${drop_id}`, {
						title: received,
						body: offer?.items.map((item) => item.name).join(', ') ?? '',
						kind: 'transferComplete',
						openLabel: t('jobs.notificationOpen')
					});
					toast.success(
						received,
						{
							id: toastId(drop_id),
							duration: 8000,
							action:
								first && platform.revealFile
									? {
											label: t('wingdrop.showInFolder'),
											onClick: () => void platform.revealFile?.(first)
										}
									: undefined
						}
					);
					break;
				}
			}
		};

		client
			.subscribeFiltered({event_types: ['WingdropOffered', 'WingdropUpdated']}, handle)
			.then((unsub) => {
				if (cancelled) unsub();
				else {
					unsubscribe = unsub;
					setPoll(false);
					void incoming.refetch();
				}
			})
			.catch(() => {
				if (!cancelled) setPoll(true);
			});
		return () => {
			cancelled = true;
			unsubscribe?.();
		};
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [client]);

	return null;
}

function WingdropOfferDialog(props: UseDialogProps & {offer: WingdropOffer}) {
	const {t} = useTranslation('dialogs');
	const dialog = useDialog(props);
	const form = useForm();
	const respond = useCoreMutation('network.wingdrop.respond');
	const answered = useRef(false);
	const {peers, save} = useWingdropTrust();
	const [trust, setTrust] = useState(false);
	const {offer} = props;
	const {data: incoming} = useIncomingDrops();
	const state = incoming?.find((drop) => drop.offer.id === offer.id)?.state;

	// Answered in another window or on another client, or out of time.
	useEffect(() => {
		if (!state || state === 'pending') return;
		markSettled(offer.id);
		dialogManager.setState(props.id, {open: false});
	}, [state, offer.id, props.id]);

	const answer = async (accept: boolean) => {
		if (answered.current || settled.has(offer.id)) return false;
		answered.current = true;
		try {
			await respond.mutateAsync({drop_id: offer.id, accept});
			markSettled(offer.id);
			return true;
		} catch (error) {
			answered.current = false;
			toast.error(t('wingdrop.answerFailed', {error: error instanceof Error ? error.message : String(error)}));
			return false;
		}
	};

	useEffect(() => {
		closers.set(offer.id, () => dialogManager.setState(props.id, {open: false}));
		return () => {
			closers.delete(offer.id);
		};
	}, [offer.id, props.id]);

	const shownItems = offer.items.slice(0, 5);
	// Only a paired device this daemon can trust, and that is not trusted yet.
	const canTrust =
		!!peers?.some((peer) => peer.device_id === offer.from_device_id && !peer.auto_accept);
	return (
		<Dialog
			dialog={dialog}
			form={form}
			title={t('wingdrop.title', {name: offer.from_device_name})}
			icon={<PaperPlaneTilt size={20} weight="fill" className="text-accent" />}
			ctaLabel={t('wingdrop.accept')}
			closeLabel={t('wingdrop.decline')}
			onSubmit={form.handleSubmit(async () => {
				if (!(await answer(true))) return;
				dialogManager.setState(props.id, {open: false});
				if (trust) await save(offer.from_device_id, offer.from_device_name, true);
			})}
			onCancelled={() => void answer(false)}
			formClassName="!min-w-[380px] !max-w-[420px]"
		>
			<div className="flex flex-col gap-3 py-3 text-sm">
				<p className="text-ink">
					{t('wingdrop.summary', {
						count: Number(offer.file_count),
						size: formatBytes(Number(offer.total_bytes))
					})}
				</p>
				<ul className="bg-app-box border-app-line space-y-1 rounded-md border p-2">
					{shownItems.map((item) => (
						<li key={item.name} className="text-ink-dull flex justify-between gap-3 truncate">
							<span className="truncate">
								{item.name}
								{item.is_dir ? '/' : ''}
							</span>
							<span className="shrink-0">{formatBytes(Number(item.size))}</span>
						</li>
					))}
					{offer.items.length > shownItems.length && (
						<li className="text-ink-faint">
							{t('wingdrop.more', {count: offer.items.length - shownItems.length})}
						</li>
					)}
				</ul>
				{canTrust && (
					<div>
						<RadixCheckbox
							checked={trust}
							onCheckedChange={(checked) => setTrust(checked === true)}
							label={t('wingdrop.trust.always', {name: offer.from_device_name})}
						/>
						{trust && (
							<div role="alert" className="text-ink-dull mt-2 text-xs leading-relaxed">
								<TrustWarning />
							</div>
						)}
					</div>
				)}
			</div>
		</Dialog>
	);
}
