import {X} from '@phosphor-icons/react';
import {useLayoutEffect, useRef, type ReactNode} from 'react';
import {useTranslation} from '../../i18n';
import './explorerTools.css';

export function ExplorerDialog({
	title,
	icon,
	close,
	children
}: {
	title: string;
	icon: ReactNode;
	close: () => void;
	children: ReactNode;
}) {
	const ref = useRef<HTMLDialogElement>(null);
	const {t} = useTranslation('explorer');
	useLayoutEffect(() => {
		const dialog = ref.current!;
		// A menu item disappears when selected. Return focus to its trigger instead.
		const menu = document.activeElement?.closest('[role="menu"]');
		const trigger = document.getElementById(menu?.getAttribute('aria-labelledby') ?? '');
		dialog.showModal();
		return () => {
			dialog.close();
			if (trigger?.isConnected) trigger.focus();
		};
	}, []);
	return (
		<dialog
			ref={ref}
			aria-label={title}
			className="explorer-dialog bg-app text-sidebar-ink"
			onCancel={(e) => {
				e.preventDefault();
				close();
			}}
			onKeyDown={(e) => e.stopPropagation()}
			onClick={(e) => {
				e.stopPropagation();
				if (e.target === e.currentTarget) close();
			}}
		>
			<section aria-label={title}>
				<header>
					<span className="bg-accent/10 text-accent flex size-9 items-center justify-center rounded-xl">
						{icon}
					</span>
					<h2 className="flex-1 text-base font-semibold">{title}</h2>
					<button
						className="dismiss"
						aria-label={t('search.libraryTools.close')}
						onClick={close}
					>
						<X size={17} />
					</button>
				</header>
				<div className="tool-body">{children}</div>
			</section>
		</dialog>
	);
}
