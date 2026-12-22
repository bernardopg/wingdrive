import {DotsThree} from '@phosphor-icons/react';
import clsx from 'clsx';
import type {MouseEventHandler} from 'react';

import {useTranslation} from '../../i18n';

/** Opens a device's menu without a right click. */
export function DeviceMenuButton({
	name,
	onClick,
	className
}: {
	name: string;
	onClick: MouseEventHandler<HTMLElement>;
	className?: string;
}) {
	const {t} = useTranslation('navigation');
	const label = t('devices.actions', {name});
	return (
		<button
			type="button"
			aria-haspopup="menu"
			aria-label={label}
			title={label}
			onClick={onClick}
			className={clsx(
				'focus-visible:ring-accent shrink-0 rounded-md p-1 outline-none transition-colors focus-visible:ring-2',
				className
			)}
		>
			<DotsThree size={16} weight="bold" aria-hidden="true" />
		</button>
	);
}
