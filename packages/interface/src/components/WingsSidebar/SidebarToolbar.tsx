import {DotsThree} from '@phosphor-icons/react';
import {CircleButton, DropdownMenu} from '@wingdrive/primitives';
import {Fragment, useLayoutEffect, useRef, useState, type ElementType, type ReactNode} from 'react';

import {useTranslation} from '../../i18n';

export type ToolbarAction = {id: string} & (
	/** A control that opens its own popover; it never moves to the overflow menu. */
	| {control: ReactNode}
	| {icon: ElementType; label: string; onSelect(): void}
);

const BUTTON_WIDTH = 32;
const MIN_GAP = 4;

/**
 * Splits `actions` for a toolbar `width` pixels wide. The first ones stay; when they do not
 * all fit, one slot goes to the overflow button.
 */
export function fitToolbar(actions: ToolbarAction[], width: number) {
	const slots = Math.floor((width + MIN_GAP) / (BUTTON_WIDTH + MIN_GAP));
	if (actions.length <= slots) return {visible: actions, overflow: []};
	const visible: ToolbarAction[] = [];
	const overflow: Extract<ToolbarAction, {label: string}>[] = [];
	const room = Math.max(slots - 1, 0);
	for (const action of actions) {
		if ('control' in action || visible.length < room) visible.push(action);
		else overflow.push(action);
	}
	return {visible, overflow};
}

/** The buttons at the foot of the sidebar, in order of importance; what does not fit goes in a menu. */
export function SidebarToolbar({actions}: {actions: ToolbarAction[]}) {
	const {t} = useTranslation('navigation');
	const ref = useRef<HTMLDivElement>(null);
	const [width, setWidth] = useState(0);
	useLayoutEffect(() => {
		const element = ref.current;
		if (!element) return;
		const update = () => setWidth(element.clientWidth);
		update();
		const observer = new ResizeObserver(update);
		observer.observe(element);
		return () => observer.disconnect();
	}, []);

	const {visible, overflow} = fitToolbar(actions, width);
	return (
		<div
			ref={ref}
			role="group"
			aria-label={t('sidebar.toolbar')}
			className="border-sidebar-line/60 flex min-w-0 shrink-0 items-center justify-between border-t pt-2"
		>
			{visible.map((action) =>
				'control' in action ? (
					<Fragment key={action.id}>{action.control}</Fragment>
				) : (
					<CircleButton key={action.id} icon={action.icon} title={action.label} onClick={action.onSelect} />
				)
			)}
			{overflow.length > 0 && (
				<DropdownMenu.Root>
					<DropdownMenu.Trigger asChild>
						<CircleButton icon={DotsThree} title={t('common.moreActions')} />
					</DropdownMenu.Trigger>
					<DropdownMenu.Content side="top" align="end" sideOffset={8} collisionPadding={8} className="min-w-[180px]">
						{overflow.map(({id, icon: Icon, label, onSelect}) => (
							<DropdownMenu.Item key={id} onSelect={onSelect}>
								<Icon className="mr-2 size-4 shrink-0" weight="bold" />
								<span className="truncate">{label}</span>
							</DropdownMenu.Item>
						))}
					</DropdownMenu.Content>
				</DropdownMenu.Root>
			)}
		</div>
	);
}
