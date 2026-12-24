import type {WingdropCause, WingdropHistoryEntry, WingdropOutgoing} from '@wingdrive/ts-client';

import {i18n} from '../../i18n';

/** What `JobError` and `NetworkingError` put before the text of an error. */
const ERROR_PREFIX = /^(?:(?:Error in job execution|Job execution failed|Connection failed|Protocol error|Transport error): )+/i;

/**
 * The text of an error without a cause, for a send that never became a drop and for one from
 * before the daemon started. It stays in the language of the core.
 */
export function describeWingdropError(error: string): string {
	return error.trim().replace(ERROR_PREFIX, '') || i18n.t('dialogs:wingdrop.errors.unknown');
}

/** Null: the reason text says all there is. */
const SENT_CAUSES: Record<Exclude<WingdropCause, 'sender_cancelled'>, string | null> = {
	receiver_cancelled: 'cancelledByReceiver',
	no_answer: 'noAnswer',
	unreachable: 'unreachable',
	networking_off: 'networkingOff',
	not_paired: 'notPaired',
	turned_off: 'turnedOff',
	refused: 'refused',
	not_writable: 'notWritable',
	no_space: 'noSpace',
	transfer_failed: 'fileFailed',
	incomplete: 'notKept',
	unconfirmed: 'unconfirmed',
	source_changed: 'sourceChanged',
	interrupted: 'interrupted',
	other: null
};

/** Why a drop this device sent was not delivered; null while it runs, or when it arrived or was cancelled here. */
export function describeSentDrop(drop: WingdropOutgoing): string | null {
	const {device_name: name, state, cause} = drop;
	if (state === 'declined') return i18n.t('dialogs:wingdrop.errors.declined', {name});
	if (state !== 'failed' && state !== 'expired' && state !== 'cancelled') return null;
	return sentCauseText(name, cause, drop.reason);
}

function sentCauseText(
	name: string,
	cause: WingdropCause | null | undefined,
	reasonText: string | null | undefined
): string | null {
	if (cause === 'sender_cancelled') return null;
	const reason = reasonText ?? '';
	const key = cause && SENT_CAUSES[cause];
	if (!key) return describeWingdropError(reason);
	if (cause !== 'transfer_failed') {
		return i18n.t(`dialogs:wingdrop.errors.${key}`, {name, reason: reason.replace(ERROR_PREFIX, '')});
	}
	// The core writes the file first: "photo.jpg: no space left".
	const [, file, detail] = /^(.+?): (.+)$/s.exec(reason) ?? [];
	if (!file || !detail) return describeWingdropError(reason);
	return i18n.t(`dialogs:wingdrop.errors.${key}`, {name, file, reason: detail.replace(ERROR_PREFIX, '')});
}

/** Null: somebody stopped it, which needs no reason. */
const RECEIVED_CAUSES: Partial<Record<WingdropCause, string | null>> = {
	sender_cancelled: null,
	receiver_cancelled: null,
	unreachable: 'noResponse',
	incomplete: 'incomplete',
	not_paired: 'unpaired',
	no_answer: 'noAnswer',
	transfer_failed: 'sendFailed',
	not_writable: 'notWritable',
	no_space: 'noSpace',
	source_changed: 'sourceChanged',
	interrupted: 'interrupted'
};

/** The reason to show for a drop on its way to this device that stopped; null when there is none to show. */
export function cancelReason(cause: WingdropCause | null | undefined, reason: string | null | undefined): string | null {
	const key = cause ? RECEIVED_CAUSES[cause] : undefined;
	if (key === null) return null;
	return key ? i18n.t(`dialogs:wingdrop.reasons.${key}`) : reason || null;
}

/** How a drop of the history ended. */
export function describeEnd({direction, result, cause, reason, device_name: name}: WingdropHistoryEntry): string {
	const sent = direction === 'sent';
	switch (result) {
		case 'completed':
			return i18n.t(sent ? 'dialogs:wingdrop.delivered' : 'dialogs:wingdrop.history.received');
		case 'declined':
			return sent
				? i18n.t('dialogs:wingdrop.errors.declined', {name})
				: i18n.t('dialogs:wingdrop.history.declinedHere');
		case 'expired':
			return sent
				? i18n.t('dialogs:wingdrop.history.noAnswer', {name})
				: i18n.t('dialogs:wingdrop.notAnswered');
		case 'cancelled':
			if (cause === (sent ? 'sender_cancelled' : 'receiver_cancelled')) {
				return i18n.t('dialogs:wingdrop.history.stoppedHere');
			}
			if (cause === 'sender_cancelled' || cause === 'receiver_cancelled') {
				return i18n.t('dialogs:wingdrop.errors.cancelledByReceiver', {name});
			}
			break;
		case 'failed':
			break;
	}
	if (sent) return sentCauseText(name, cause, reason) ?? i18n.t('dialogs:wingdrop.stopped');
	const why = cancelReason(cause, reason);
	return why ? i18n.t('dialogs:wingdrop.stoppedReason', {reason: why}) : i18n.t('dialogs:wingdrop.stopped');
}
