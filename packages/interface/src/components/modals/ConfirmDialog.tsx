import {Dialog, dialogManager, useDialog, type UseDialogProps} from '@wingdrive/primitives';
import clsx from 'clsx';
import type {ReactNode} from 'react';
import {useForm} from 'react-hook-form';

import {i18n} from '../../i18n';

export interface ConfirmDialogOptions {
	title: string;
	icon?: ReactNode;
	body: ReactNode;
	confirmLabel: string;
	/** "Cancel" unless given */
	closeLabel?: string;
	danger?: boolean;
}

/** Asks in a dialog; true only when the user presses the confirm button. */
export function confirmDialog(options: ConfirmDialogOptions): Promise<boolean> {
	return new Promise((resolve) => {
		void dialogManager
			.create((props: UseDialogProps) => (
				<ConfirmDialog {...props} {...options} onConfirm={() => resolve(true)} />
			))
			// Closed in any other way, Escape and a click outside included.
			.then(() => resolve(false));
	});
}

function ConfirmDialog(props: UseDialogProps & ConfirmDialogOptions & {onConfirm(): void}) {
	const dialog = useDialog(props);
	const form = useForm();
	return (
		<Dialog
			dialog={dialog}
			form={form}
			title={props.title}
			icon={props.icon}
			ctaLabel={props.confirmLabel}
			ctaDanger={props.danger}
			closeLabel={props.closeLabel ?? i18n.t('dialogs:common.cancel')}
			onSubmit={form.handleSubmit(() => {
				props.onConfirm();
				dialogManager.setState(props.id, {open: false});
			})}
			formClassName={clsx(
				'!max-w-[min(440px,94vw)]',
				// `ctaDanger` leaves a single confirm button without a fill.
				props.danger && '[&_button[type=submit]]:!border-status-error [&_button[type=submit]]:!bg-status-error'
			)}
		>
			<div className="text-ink-dull space-y-2 text-sm leading-relaxed">{props.body}</div>
		</Dialog>
	);
}
