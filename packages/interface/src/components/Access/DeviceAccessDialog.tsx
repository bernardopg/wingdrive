import {Eye} from '@phosphor-icons/react';
import {Dialog, dialogManager, useDialog, type UseDialogProps} from '@wingdrive/primitives';
import {currentChoice} from '@wingdrive/ts-client';
import {useForm} from 'react-hook-form';

import {useTranslation} from '../../i18n';
import {DeviceChoiceForm} from './DeviceChoiceForm';
import {DIALOG_CLASS} from './parts';
import {useDeviceChoice} from './useAccess';

/**
 * Opens the page of a paired device: what it may see, the role in each library, and the question
 * itself. Resolves when it closes. Closing without an answer sends nothing.
 */
export function openDeviceAccess(deviceId: string, name: string, asked = false): Promise<void> {
	return dialogManager.create((props: UseDialogProps) => (
		<DeviceAccessDialog {...props} deviceId={deviceId} name={name} asked={asked} />
	));
}

function DeviceAccessDialog(props: UseDialogProps & {deviceId: string; name: string; asked: boolean}) {
	const {t} = useTranslation('dialogs');
	const dialog = useDialog(props);
	const form = useForm();
	const state = useDeviceChoice(props.deviceId);
	const isOpenQuestion = !!state.access && currentChoice(state.access) === null;
	return (
		<Dialog
			dialog={dialog}
			form={form}
			title={t('access.question')}
			icon={<Eye size={20} weight="fill" className="text-symbol shrink-0" />}
			ctaLabel={state.access && !state.saved ? t('access.save') : undefined}
			submitDisabled={!state.isChanged}
			closeLabel={t(state.saved ? 'access.done' : isOpenQuestion ? 'access.notNow' : 'access.close')}
			onSubmit={form.handleSubmit(state.submit)}
			formClassName={DIALOG_CLASS}
		>
			<DeviceChoiceForm state={state} name={props.name} intro={props.asked && isOpenQuestion ? 'asked' : 'choose'} />
		</Dialog>
	);
}
