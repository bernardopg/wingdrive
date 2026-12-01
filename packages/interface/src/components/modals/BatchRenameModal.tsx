import { Textbox } from "@phosphor-icons/react";
import {
	Dialog,
	dialogManager,
	Input,
	Label,
	toast,
	useDialog,
	type UseDialogProps,
} from "@wingdrive/primitives";
import { fileDisplayName, type File } from "@wingdrive/ts-client";
import { useState } from "react";
import { useForm } from "react-hook-form";
import { useLibraryMutation } from "../../contexts/WingDriveContext";
import { useRefetchFileListings } from "../../hooks/useRefetchFileListings";
import { useUndo } from "../../hooks/useUndo";
import { useWaitForJob } from "../../hooks/useWaitForJob";
import { planBatchRename, type BatchRenameError, type BatchRenameRule } from "./batchRename";
import { useTranslation } from "../../i18n";

// The codes of `planBatchRename`, so a new one cannot be left without a message.
const ERROR_LABEL: Record<BatchRenameError, string> = {
	empty: "batchRename.validation.nameEmpty",
	slash: "batchRename.validation.nameContainsSlash",
	duplicate: "batchRename.validation.duplicateName",
};

interface BatchRenameDialogProps {
	id: number;
	files: File[];
}

export function useBatchRenameDialog() {
	return (files: File[]) =>
		dialogManager.create((props: UseDialogProps) => (
			<BatchRenameDialog {...(props as BatchRenameDialogProps)} files={files} />
		));
}

function BatchRenameDialog(props: BatchRenameDialogProps) {
	const { t } = useTranslation("dialogs");
	const dialog = useDialog(props);
	const form = useForm();
	const renameFile = useLibraryMutation("files.rename");
	const waitForJob = useWaitForJob();
	const refetchListings = useRefetchFileListings();
	const undo = useUndo();
	const [rule, setRule] = useState<BatchRenameRule>({
		find: "",
		replace: "",
		template: "{name}",
		start: 1,
		pad: 0,
	});

	const plan = planBatchRename(props.files, rule);
	const changes = plan
		.map((entry, index) => ({ ...entry, file: props.files[index] }))
		.filter((entry) => entry.newName !== fileDisplayName(entry.file));
	const blocked = changes.some((entry) => entry.error !== null);

	const set = <K extends keyof BatchRenameRule>(key: K, value: BatchRenameRule[K]) =>
		setRule((prev) => ({ ...prev, [key]: value }));

	const apply = async () => {
		const jobIds: string[] = [];
		let failed = 0;
		// Sequential, so a later rename never races an earlier one in the same folder.
		for (const { file, newName } of changes) {
			try {
				const { receipt, result } = await waitForJob(() =>
					renameFile.mutateAsync({ target: file.wing_path, new_name: newName }),
				);
				if (result.status !== "completed") throw new Error("rename did not complete");
				jobIds.push(receipt.id);
			} catch {
				failed += 1;
			}
		}
		refetchListings();
		// One step undoes every rename, newest first.
		undo.recordJournaled("batch rename", jobIds);
		if (failed > 0) toast.error(t("batchRename.renameFailed", { count: changes.length, failed }));
		else toast.success(t("batchRename.renamed", { count: changes.length }));
		dialogManager.setState(props.id, { open: false });
	};

	return (
		<Dialog
			dialog={dialog}
			form={form}
			title={t("batchRename.title", { count: props.files.length })}
			icon={<Textbox size={20} weight="fill" className="text-accent" />}
			ctaLabel={changes.length > 0 ? t("batchRename.renameCount", { count: changes.length }) : t("batchRename.rename")}
			submitDisabled={changes.length === 0 || blocked}
			closeLabel={t("common.cancel")}
			onSubmit={form.handleSubmit(apply)}
			formClassName="!min-w-[520px] !max-w-[520px]"
		>
			<div className="flex flex-col gap-3 py-3">
				<div className="grid grid-cols-2 gap-3">
					<Field label={t("batchRename.find")}>
						<Input value={rule.find} onChange={(e) => set("find", e.target.value)} />
					</Field>
					<Field label={t("batchRename.replaceWith")}>
						<Input value={rule.replace} onChange={(e) => set("replace", e.target.value)} />
					</Field>
				</div>
				<Field label={t("batchRename.namePattern")}>
					<Input value={rule.template} onChange={(e) => set("template", e.target.value)} />
				</Field>
				<div className="grid grid-cols-2 gap-3">
					<Field label={t("batchRename.startAt")}>
						<Input
							type="number"
							value={rule.start}
							onChange={(e) => set("start", Number(e.target.value) || 0)}
						/>
					</Field>
					<Field label={t("batchRename.digits")}>
						<Input
							type="number"
							min={0}
							max={8}
							value={rule.pad}
							onChange={(e) => set("pad", Math.min(8, Math.max(0, Number(e.target.value) || 0)))}
						/>
					</Field>
				</div>
				<div className="border-app-line max-h-56 overflow-y-auto rounded-lg border">
					{plan.map((entry, index) => {
						const file = props.files[index];
						return (
							<div
								key={file.id}
								className="border-app-line flex items-center gap-2 border-b px-3 py-1.5 text-xs last:border-b-0"
							>
								<span className="text-ink-dull min-w-0 flex-1 truncate">
									{fileDisplayName(file)}
								</span>
								<span className="text-ink-faint">→</span>
								<span
									className={
										entry.error
											? "text-status-error min-w-0 flex-1 truncate"
											: "text-ink min-w-0 flex-1 truncate"
									}
									title={entry.error ? t(ERROR_LABEL[entry.error]) : undefined}
								>
									{entry.newName}
								</span>
							</div>
						);
					})}
				</div>
			</div>
		</Dialog>
	);
}

function Field({ label, children }: { label: string; children: React.ReactNode }) {
	return (
		<div className="flex flex-col gap-1">
			<Label>{label}</Label>
			{children}
		</div>
	);
}
