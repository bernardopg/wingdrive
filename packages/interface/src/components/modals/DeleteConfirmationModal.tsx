import { fileDisplayName } from "@wingdrive/ts-client";
import { useEffect, useRef } from "react";
import { useForm } from "react-hook-form";
import { Trash, Warning } from "@phosphor-icons/react";
import {
	Dialog,
	dialogManager,
	useDialog,
	type UseDialogProps,
} from "@wingdrive/primitives";
import type { File as FileType } from "@wingdrive/ts-client";
import { File, FileStack } from "../../routes/explorer/File";
import { useTranslation } from "../../i18n";
import { useLibraryQuery } from "../../contexts/WingDriveContext";

interface DeleteConfirmationDialogProps {
	id: number;
	files: FileType[];
	permanent: boolean;
	onConfirm: () => Promise<void> | void;
	onCancelled?: () => void;
}

export function useDeleteConfirmationDialog() {
	return (options: Omit<DeleteConfirmationDialogProps, "id">) => {
		return dialogManager.create((props: UseDialogProps) => (
			<DeleteConfirmationDialog
				{...(props as DeleteConfirmationDialogProps)}
				{...options}
			/>
		));
	};
}

function DeleteConfirmationDialog(props: DeleteConfirmationDialogProps) {
	const { t } = useTranslation("dialogs");
	const dialog = useDialog(props);
	const form = useForm();

	// The primitive only invokes onCancelled from the footer button, so ESC and
	// click-outside would leave the caller's promise pending forever.
	const settled = useRef(false);
	useEffect(
		() => () => {
			if (!settled.current) props.onCancelled?.();
		},
		// eslint-disable-next-line react-hooks/exhaustive-deps
		[],
	);

	const count = props.files.length;
	const isSingle = count === 1;
	const label = props.permanent ? t("deleteConfirmation.permanentDelete") : t("deleteConfirmation.delete");
	const firstName = fileDisplayName(props.files[0]);
	const message = isSingle
		? t(props.permanent ? "deleteConfirmation.singlePermanent" : "deleteConfirmation.single", { name: firstName })
		: t(props.permanent ? "deleteConfirmation.multiplePermanent" : "deleteConfirmation.multiple", { count });

	const handleConfirm = async () => {
		settled.current = true;
		await props.onConfirm();
		// The Dialog primitive does not close itself on submit
		dialogManager.setState(props.id, { open: false });
	};

	const handleCancel = () => {
		settled.current = true;
		props.onCancelled?.();
	};

	return (
		<Dialog
			dialog={dialog}
			form={form}
			title={isSingle ? t("deleteConfirmation.titleSingle") : t("deleteConfirmation.titleMultiple", { count })}
			icon={
				<Trash
					size={20}
					weight="fill"
					className="text-status-error"
				/>
			}
			ctaLabel={label}
			ctaDanger
			closeLabel={t("common.cancel")}
			onSubmit={form.handleSubmit(handleConfirm)}
			onCancelled={handleCancel}
			formClassName="!min-w-[380px] !max-w-[380px]"
		>
			<div className="flex flex-col gap-4 py-4">
				{/* File thumbnails */}
				<div className="flex items-center justify-center py-2">
					{isSingle ? (
						<File.Thumb file={props.files[0]} size={64} />
					) : (
						<FileStack files={props.files.slice(0, 3)} size={64} />
					)}
				</div>

				{/* Warning */}
				<div className="flex items-start gap-2 rounded-md border border-status-error/30 bg-status-error/10 p-3">
					<Warning
						className="mt-0.5 size-5 flex-shrink-0 text-status-error"
						weight="fill"
					/>
					<div className="flex-1">
						<div className="text-sm font-medium text-ink">
							{message}
						</div>
						{/* A permanent delete goes nowhere: the trash line would contradict it. */}
						{!props.permanent && (
							<div className="mt-0.5 text-xs text-ink-dull">
								{isSingle
									? props.files[0].kind === "Directory"
										? t("deleteConfirmation.folderMovedToTrash")
										: t("deleteConfirmation.fileMovedToTrash")
									: t("deleteConfirmation.itemsMovedToTrash")}
							</div>
						)}
						{props.permanent && (
							<div className="mt-0.5 text-xs text-status-error">
								{t("deleteConfirmation.permanentWarning")}
							</div>
						)}
						<LastCopyNote files={props.files} />
					</div>
				</div>
			</div>
		</Dialog>
	);
}

/**
 * How many of the files hold the last copy of their content in the library,
 * from the daemon's read-only preflight. Files the index cannot vouch for are
 * reported as unknown, never as backed up.
 */
function LastCopyNote({ files }: { files: FileType[] }) {
	const { t } = useTranslation("dialogs");
	const { data: plan } = useLibraryQuery({
		type: "files.preflight",
		input: {
			operation: "Delete",
			sources: files.map((file) => file.wing_path),
			destination: null,
			on_conflict: null,
		},
	});
	const lastCopies = plan?.last_copies ?? 0;
	const unknown = plan?.unknown_files ?? 0;
	if (!plan || (lastCopies === 0 && unknown === 0)) return null;

	return (
		<div className="mt-1.5 space-y-0.5 text-xs">
			{lastCopies > 0 && (
				<div className="text-status-error">
					{t("deleteConfirmation.lastCopies", { count: lastCopies })}
				</div>
			)}
			{unknown > 0 && (
				<div className="text-ink-dull">
					{t("deleteConfirmation.unknownCopies", { count: unknown })}
				</div>
			)}
		</div>
	);
}
