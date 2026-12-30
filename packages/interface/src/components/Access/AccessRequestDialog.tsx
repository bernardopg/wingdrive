import {Books, Laptop} from '@phosphor-icons/react';
import {Button, Dialog, dialogManager, toast, useDialog, type UseDialogProps} from '@wingdrive/primitives';
import {accessProblem, type AccessQuestion, type AccessRequest} from '@wingdrive/ts-client';
import {useEffect, useRef, useState} from 'react';
import {useForm} from 'react-hook-form';

import {useCoreMutation} from '../../contexts/WingDriveContext';
import {useTranslation} from '../../i18n';
import {CompareCode, DIALOG_CLASS, NotLoaded, Note, problemText} from './parts';
import {useAccessRequests, useLibraryAccess} from './useAccess';

/** A question that is answered with yes or no. "What may this device see?" has its own dialog. */
export type YesNoQuestion = Exclude<AccessQuestion, {type: 'look'}>;

/**
 * Opens a question of another device: it wants to manage a library, or to put a copy of one
 * here. Closing it leaves the question open.
 */
export function openAccessRequest(request: AccessRequest, question: YesNoQuestion): Promise<void> {
	return dialogManager.create((props: UseDialogProps) => (
		<AccessRequestDialog {...props} request={request} question={question} />
	));
}

function AccessRequestDialog(props: UseDialogProps & {request: AccessRequest; question: YesNoQuestion}) {
	const {t} = useTranslation('dialogs');
	const {id, request, question} = props;
	const dialog = useDialog(props);
	const form = useForm();
	const requests = useAccessRequests();
	const answer = useCoreMutation('access.answer_request');
	const [isAccepted, setAccepted] = useState(false);
	const answered = useRef(false);
	const names = {name: request.device_name, library: question.library_name};
	const close = () => dialogManager.setState(id, {open: false});

	const isOpen = requests.data?.some((open) => open.id === request.id);
	useEffect(() => {
		// Answered in another window or on another client, or the pairing ended.
		if (isOpen !== false || answered.current) return;
		toast.info(t('access.problems.gone'));
		dialogManager.setState(id, {open: false});
	}, [isOpen, id, t]);

	const content = useRef<HTMLDivElement>(null);
	useEffect(() => {
		// The question can come while somebody types, and "Refuse" would take their next Enter. After
		// the answer the button that had the focus is gone.
		const frame = requestAnimationFrame(() => content.current?.focus());
		return () => cancelAnimationFrame(frame);
	}, [isAccepted]);

	const send = async (accept: boolean) => {
		if (answer.isPending) return;
		answered.current = true;
		try {
			await answer.mutateAsync({request_id: request.id, accept});
			if (accept) setAccepted(true);
			else {
				toast.info(t(question.type === 'manager' ? 'access.manager.refused' : 'access.copy.refused', names));
				close();
			}
		} catch {
			// The question is still open, or the reason says that it ended.
			answered.current = false;
		}
	};

	const problem = answer.error ? accessProblem(answer.error) : null;
	const isManager = question.type === 'manager';
	const Icon = isManager ? Laptop : Books;
	return (
		<Dialog
			dialog={dialog}
			form={form}
			title={
				isAccepted
					? t('access.manager.done')
					: t(isManager ? 'access.manager.title' : 'access.copy.title', names)
			}
			icon={<Icon size={20} weight="fill" className="text-symbol shrink-0" />}
			ctaLabel={isAccepted ? undefined : t(isManager ? 'access.manager.accept' : 'access.copy.accept')}
			closeLabel={t(isAccepted ? 'access.done' : 'access.notNow')}
			buttonsSideContent={
				!isAccepted && (
					<Button type="button" size="sm" variant="gray" disabled={answer.isPending} onClick={() => void send(false)}>
						{t('access.manager.refuse')}
					</Button>
				)
			}
			onSubmit={form.handleSubmit(() => send(true))}
			formClassName={DIALOG_CLASS}
		>
			<div ref={content} tabIndex={-1} className="text-ink space-y-3 text-sm outline-none">
				{isAccepted ? (
					isManager ? (
						<Accepted libraryId={question.library_id} libraryName={question.library_name} />
					) : (
						<p role="status">{t('access.copy.accepted', names)}</p>
					)
				) : question.type === 'manager' ? (
					<>
						<p>{t('access.manager.body', names)}</p>
						{question.replaces && <Note tone="warning">{t('access.manager.replaces', names)}</Note>}
						<p>{t('access.manager.compare', names)}</p>
						<CompareCode code={question.code} label={t('access.library.code')} />
						<p className="text-ink-dull text-xs">{t('access.manager.where', names)}</p>
					</>
				) : (
					<>
						<p>{t('access.copy.body', names)}</p>
						{/* A device that somebody paired here brings a copy without this question. */}
						<Note tone="warning">{t('access.copy.introduced', names)}</Note>
					</>
				)}
				{problem && !isAccepted && (
					<Note tone="warning" role="alert">
						{isManager || problem.kind === 'gone' || problem.kind === 'old_version'
							? problemText(problem, t)
							: t('access.copy.failed', names)}
					</Note>
				)}
			</div>
		</Dialog>
	);
}

/** Who manages the library now, as the core says, and not as the question said. */
function Accepted({libraryId, libraryName}: {libraryId: string; libraryName: string}) {
	const {t} = useTranslation('dialogs');
	const {data, error, refetch, isFetchedAfterMount} = useLibraryAccess(libraryId);
	// What was read before the answer names the manager of that time.
	if (!isFetchedAfterMount || !data?.manager_name) {
		return <NotLoaded problem={error ? accessProblem(error) : null} retry={() => void refetch()} />;
	}
	return (
		<div role="status" className="space-y-3">
			<p>{t('access.manager.accepted', {name: data.manager_name, library: libraryName})}</p>
			{data.code && <CompareCode code={data.code} label={t('access.library.code')} />}
		</div>
	);
}
