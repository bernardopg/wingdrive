import {i18n} from '../../i18n';

/** What `JobError` and `NetworkingError` put before the text the send job wrote. */
const ERROR_PREFIX = /^(?:(?:Error in job execution|Job execution failed|Connection failed|Protocol error|Transport error): )+/i;

type Pattern = [pattern: RegExp, key: string, groups?: string[]];

/** Texts the core uses when a send ends early (`core/src/ops/network/wingdrop/job.rs`). */
const PATTERNS: Pattern[] = [
	[/declined the files$/i, 'declined'],
	[/did not answer in time$|^No answer in time$/i, 'noAnswer'],
	[/cancelled the drop$|^Cancelled by the receiving device$/i, 'cancelledByReceiver'],
	[/is not accepting Wingdrop files/i, 'turnedOff'],
	[/Networking is not running/i, 'networkingOff'],
	[/Device not found|not paired|no longer paired/i, 'notPaired'],
	[/^Could not reach /i, 'unreachable'],
	[/^The files were sent, but .+ did not confirm the drop/i, 'unconfirmed'],
	[/did not keep the files: (.+)$/is, 'notKept', ['reason']],
	[/^Sending (.+?) failed: (.+)$/is, 'fileFailed', ['file', 'reason']],
	[/refused the offer: (.+)$/is, 'refused', ['reason']]
];

/** Why a drop to `name` did not go through, in the user's language. Unknown errors stay as they are. */
export function describeWingdropError(error: string, name: string): string {
	const text = error.trim().replace(ERROR_PREFIX, '');
	for (const [pattern, key, groups = []] of PATTERNS) {
		const match = pattern.exec(text);
		if (!match) continue;
		const values = Object.fromEntries(groups.map((group, index) => [group, match[index + 1] ?? '']));
		if (values.file) values.file = values.file.split(/[\\/]/).pop() || values.file;
		if (values.reason) values.reason = values.reason.replace(ERROR_PREFIX, '');
		return i18n.t(`dialogs:wingdrop.errors.${key}`, {name, ...values});
	}
	return text || i18n.t('dialogs:wingdrop.errors.unknown');
}

/** Why a drop on its way to this device ended (`core/src/service/wingdrop.rs`). */
const CANCEL_REASONS: [pattern: RegExp, key: string][] = [
	[/^The connection was lost$/i, 'connectionLost'],
	[/^The sending device stopped responding$/i, 'noResponse'],
	[/^The sender finished before every offered file arrived$/i, 'incomplete'],
	[/^The devices are no longer paired$/i, 'unpaired'],
	[/^No answer in time$/i, 'noAnswer'],
	[/^Sending .+ failed$/is, 'sendFailed']
];

/** The reason to show for a drop that stopped; null when it only says that it was stopped. */
export function cancelReason(reason: string | null | undefined): string | null {
	if (!reason || /^Cancelled by /i.test(reason)) return null;
	const key = CANCEL_REASONS.find(([pattern]) => pattern.test(reason))?.[1];
	return key ? i18n.t(`dialogs:wingdrop.reasons.${key}`) : reason;
}
