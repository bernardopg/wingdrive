import {CaretRight, Question, ShieldWarning} from '@phosphor-icons/react';
import {CircleButton, Dialog, dialogManager, useDialog, type UseDialogProps} from '@wingdrive/primitives';
import {nextQuestion, type WaitingAnswer} from '@wingdrive/ts-client';
import type {TFunction} from 'i18next';
import {useCallback, useEffect, useMemo} from 'react';
import {useForm} from 'react-hook-form';

import {usePlatform} from '../../contexts/PlatformContext';
import {i18n, useTranslation} from '../../i18n';
import {isFilePickerWindow} from '../FilePicker/filePicker';
import {confirmDialog} from '../modals/ConfirmDialog';
import {TopBarItem, TopBarPortal} from '../../TopBar';
import {useIncomingDrops} from '../Wingdrop/useDrops';
import {openAccessRequest} from './AccessRequestDialog';
import {openDeviceAccess} from './DeviceAccessDialog';
import {openManageLibrary} from './ManageLibraryDialog';
import {DIALOG_CLASS} from './parts';
import {seenQuestions, useIsInDialog} from './questionQueue';
import {useWaitingAnswers} from './useAccess';

/** Opens the dialog that answers one waiting question. */
export function openWaiting(item: WaitingAnswer): Promise<void> {
	seenQuestions.add(item.id);
	switch (item.kind) {
		case 'setup':
			return openManageLibrary(item.libraryId, item.libraryName);
		case 'device':
			seenQuestions.add(`device:${item.deviceId}`);
			return openDeviceAccess(item.deviceId, item.deviceName, item.asked);
		case 'request':
			return item.request.question.type === 'look'
				? openDeviceAccess(item.request.device_id, item.request.device_name, true)
				: openAccessRequest(item.request, item.request.question);
	}
}

/**
 * Asks what waits, one question after the other. Mounted once per window, next to the prompts of
 * Wingdrop.
 *
 * A question never opens over another dialog, and not while a Wingdrop waits: that one runs out
 * of time, a question does not. Each question interrupts once, and `WaitingEntry` keeps it.
 */
export function AccessQuestions() {
	const platform = usePlatform();
	const waiting = useWaitingAnswers();
	const {data: drops} = useIncomingDrops();
	const isInDialog = useIsInDialog();
	const isBusy =
		isInDialog ||
		!!drops?.some((drop) => drop.state === 'pending') ||
		isFilePickerWindow(platform.getCurrentWindowLabel?.());

	useEffect(() => {
		if (isBusy) return;
		const next = nextQuestion(waiting, seenQuestions);
		if (next) void openWaiting(next);
		else void tellAboutDevices(waiting);
	}, [waiting, isBusy]);

	return null;
}

/**
 * Says once that paired devices have no access. Before 3.21 a pairing gave it, so after the
 * update a device can lose what nobody ever chose. A device that was paired since then had its
 * question at the end of the pairing.
 */
async function tellAboutDevices(waiting: readonly WaitingAnswer[]) {
	const devices = waiting.filter((item) => item.kind === 'device' && !seenQuestions.has(`device:${item.deviceId}`));
	if (devices.length === 0) return;
	seenQuestions.add(...devices.map((item) => (item.kind === 'device' ? `device:${item.deviceId}` : item.id)));
	const isChoosing = await confirmDialog({
		title: i18n.t('dialogs:access.notice.title'),
		icon: <ShieldWarning size={20} weight="fill" className="text-symbol shrink-0" />,
		body: (
			<>
				<p>{i18n.t('dialogs:access.notice.body')}</p>
				<ul className="text-ink list-disc pl-4">
					{devices.map((item) => item.kind === 'device' && <li key={item.id}>{item.deviceName}</li>)}
				</ul>
				<p>{i18n.t('dialogs:access.notice.wingdrop')}</p>
			</>
		),
		confirmLabel: i18n.t('dialogs:access.notice.choose'),
		closeLabel: i18n.t('dialogs:access.notice.later')
	});
	if (isChoosing) openAll(devices);
}

function describe(item: WaitingAnswer, t: TFunction<'dialogs'>): {title: string; hint?: string} {
	switch (item.kind) {
		case 'setup':
			return {title: t('access.list.setup', {library: item.libraryName}), hint: t('access.list.setupHint')};
		case 'device':
			return {title: t('access.list.device', {name: item.deviceName}), hint: t('access.list.deviceHint')};
		case 'request': {
			const {question, device_name: name} = item.request;
			if (question.type === 'look') return {title: t('access.list.device', {name}), hint: t('access.list.deviceHint')};
			return {
				title: t(question.type === 'manager' ? 'access.manager.title' : 'access.copy.title', {
					name,
					library: question.library_name
				})
			};
		}
	}
}

/** Opens the only question, or the list of them. */
function openAll(waiting: readonly WaitingAnswer[]) {
	const [first, ...more] = waiting;
	if (first && more.length === 0) void openWaiting(first);
	else void dialogManager.create((props: UseDialogProps) => <WaitingList {...props} />);
}

function WaitingList(props: UseDialogProps) {
	const {t} = useTranslation('dialogs');
	const dialog = useDialog(props);
	const form = useForm();
	const waiting = useWaitingAnswers();
	return (
		<Dialog
			dialog={dialog}
			form={form}
			title={t('access.waiting')}
			description={t('access.list.description')}
			icon={<Question size={20} weight="fill" className="text-symbol shrink-0" />}
			closeLabel={t('access.close')}
			formClassName={DIALOG_CLASS}
		>
			{waiting.length === 0 ? (
				<p role="status" className="text-ink-dull text-sm">
					{t('access.list.empty')}
				</p>
			) : (
				<ul className="border-app-line divide-app-line divide-y rounded-lg border">
					{waiting.map((item) => {
						const {title, hint} = describe(item, t);
						return (
							<li key={item.id}>
								<button
									type="button"
									className="hover:bg-app-hover focus-visible:ring-accent flex w-full items-center gap-3 rounded-lg px-3 py-2.5 text-left outline-none focus-visible:ring-2"
									onClick={() => void openWaiting(item)}
								>
									<span className="min-w-0 flex-1">
										<span className="text-ink block text-sm font-medium">{title}</span>
										{hint && <span className="text-ink-dull block text-xs">{hint}</span>}
									</span>
									<CaretRight className="text-symbol size-4 shrink-0" weight="bold" aria-hidden="true" />
								</button>
							</li>
						);
					})}
				</ul>
			)}
		</Dialog>
	);
}

/** The lasting entry in the sidebar while something waits; nothing otherwise. */
export function WaitingEntry() {
	const {t} = useTranslation('dialogs');
	const waiting = useWaitingAnswers();
	if (waiting.length === 0) return null;
	return (
		<button
			type="button"
			aria-label={t('access.list.open', {count: waiting.length})}
			className="border-sidebar-line bg-sidebar-box text-sidebar-ink hover:bg-sidebar-selected focus-visible:ring-accent flex w-full shrink-0 items-center gap-2 rounded-lg border px-2.5 py-2 text-left text-sm font-medium outline-none focus-visible:ring-2"
			onClick={() => openAll(waiting)}
		>
			<Question className="text-sidebar-symbol size-5 shrink-0" weight="fill" aria-hidden="true" />
			<span className="min-w-0 flex-1">{t('access.waiting')}</span>
			<span className="bg-accent text-accent-ink shrink-0 rounded-full px-1.5 text-xs font-semibold">
				{waiting.length}
			</span>
		</button>
	);
}

/** The same entry in the top bar, for a window whose sidebar is hidden. */
export function WaitingTopBarEntry() {
	const {t} = useTranslation('dialogs');
	const waiting = useWaitingAnswers();
	const count = waiting.length;
	const label = t('access.list.open', {count});
	const open = useCallback(() => openAll(waiting), [waiting]);
	// The top bar registers its items again for every new element.
	const button = useMemo(
		() => <CircleButton icon={Question} title={label} variant="active" onClick={open} />,
		[label, open]
	);
	if (count === 0) return null;
	return (
		<TopBarPortal
			left={
				<TopBarItem id="access-waiting" label={label} priority="high" onClick={open}>
					{button}
				</TopBarItem>
			}
		/>
	);
}
