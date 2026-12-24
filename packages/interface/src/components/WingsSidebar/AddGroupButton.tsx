import { Plus } from '@phosphor-icons/react';
import { useTranslation } from '../../i18n';
import { useAddGroupDialog } from './AddGroupModal';

interface AddGroupButtonProps {
	wingId: string;
}

export function AddGroupButton({ wingId }: AddGroupButtonProps) {
	const { t } = useTranslation('navigation');
	const addGroupDialog = useAddGroupDialog;

	return (
		<button
			onClick={() => addGroupDialog(wingId)}
			className="flex w-full items-center gap-2 rounded-lg border border-dashed border-sidebar-line/70 px-2 py-1.5 text-sm font-medium text-ink-faint hover:border-sidebar-line hover:bg-sidebar-selected/5 hover:text-sidebar-ink"
		>
			<Plus size={16} weight="bold" className="text-sidebar-symbol" />
			<span>{t('groups.add')}</span>
		</button>
	);
}
