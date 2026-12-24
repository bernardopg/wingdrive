import {ShieldWarning} from '@phosphor-icons/react';
import {useEffect, useRef} from 'react';

import {usePlatform} from '../../contexts/PlatformContext';
import {i18n} from '../../i18n';
import {useAppConfig} from '../../Settings/components';
import {confirmDialog} from '../modals/ConfirmDialog';

/**
 * Says once that a device this computer accepted without asking has to ask again: the switch
 * that covered every paired device is gone. The daemon keeps the notice until it is closed.
 */
export function useReviewSendersNotice() {
	const platform = usePlatform();
	const {config, save} = useAppConfig();
	const shown = useRef(false);
	const pending = config?.wingdrop.review_senders === true;

	useEffect(() => {
		if (!pending || shown.current) return;
		shown.current = true;
		void confirmDialog({
			title: i18n.t('dialogs:wingdrop.reviewSenders.title'),
			icon: <ShieldWarning size={20} weight="fill" className="text-status-warning shrink-0" />,
			body: (
				<>
					<p>{i18n.t('dialogs:wingdrop.reviewSenders.removed')}</p>
					<p>{i18n.t('dialogs:wingdrop.reviewSenders.choose')}</p>
				</>
			),
			confirmLabel: i18n.t('dialogs:wingdrop.reviewSenders.open'),
			closeLabel: i18n.t('dialogs:wingdrop.reviewSenders.close')
		}).then(async (review) => {
			if (review) {
				if (platform.showWindow) await platform.showWindow({type: 'Settings', page: 'services'});
				else window.open('/settings/services', '_blank');
			}
			await save({wingdrop_review_senders: false});
		}).catch((error: unknown) => console.error('Failed to open the Wingdrop settings:', error));
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [pending]);
}
