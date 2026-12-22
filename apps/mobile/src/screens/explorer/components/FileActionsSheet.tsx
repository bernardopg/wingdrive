import { fileDisplayName, type File } from "@wingdrive/ts-client";
import { ActionsSheet, type SheetAction } from "../../../components/ActionsSheet";

export type FileAction = SheetAction;

/** Bottom sheet with the actions for one file, opened by a long press (MOB-007). */
export function FileActionsSheet({
	file,
	actions,
	onClose,
}: {
	file: File;
	actions: FileAction[];
	onClose: () => void;
}) {
	return <ActionsSheet title={fileDisplayName(file)} actions={actions} onClose={onClose} />;
}
