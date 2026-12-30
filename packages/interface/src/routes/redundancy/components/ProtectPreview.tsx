import type { ProtectPreviewOutput } from "@wingdrive/ts-client";
import { Warning } from "@phosphor-icons/react";
import { useTranslation } from "../../../i18n";
import { formatBytes } from "../status";

/** What a run would copy to the chosen folder, and what it would leave out and why. */
export function ProtectPreview({ preview }: { preview: ProtectPreviewOutput }) {
	const { t } = useTranslation("navigation");
	const files = (key: string, count: number) =>
		t(`redundancy.protect.preview.${key}`, { count, formattedCount: count.toLocaleString() });
	const unlisted = preview.file_count - preview.files.length;

	return (
		<section aria-label={t("redundancy.protect.preview.title")} className="space-y-3">
			<h2 className="text-sm font-medium text-ink">{t("redundancy.protect.preview.title")}</h2>
			{preview.problem && (
				<p
					role="alert"
					className="flex items-center gap-2 rounded-lg border border-status-warning/30 bg-status-warning/5 p-3 text-sm text-ink"
				>
					<Warning size={18} weight="fill" className="shrink-0 text-status-warning" />
					{t(`redundancy.protect.targetProblem.${preview.problem}`)}
				</p>
			)}
			<ul className="space-y-1 rounded-lg border border-app-line bg-app-box/50 p-3 text-sm text-ink-dull">
				<li className="text-ink">
					{t("redundancy.protect.preview.copies", {
						count: preview.file_count,
						formattedCount: preview.file_count.toLocaleString(),
						size: formatBytes(preview.total_bytes),
					})}
				</li>
				{preview.covered_count > 0 && <li>{files("covered", preview.covered_count)}</li>}
				{preview.left_out_count > 0 && <li>{files("leftOut", preview.left_out_count)}</li>}
				{preview.available_bytes != null && (
					<li>
						{t("redundancy.protect.preview.space", {
							free: formatBytes(preview.available_bytes),
							reserve: formatBytes(preview.reserve_bytes),
						})}
					</li>
				)}
			</ul>

			{preview.files.length > 0 && (
				<div className="max-h-72 overflow-auto rounded-lg border border-app-line bg-app-box/50">
					<table className="w-full table-fixed text-left text-xs">
						<thead className="sticky top-0 bg-app-box text-ink-dull">
							<tr>
								<th scope="col" className="p-2 font-medium">
									{t("redundancy.protect.preview.file")}
								</th>
								<th scope="col" className="w-20 p-2 text-right font-medium">
									{t("redundancy.protect.preview.size")}
								</th>
								<th scope="col" className="p-2 font-medium">
									{t("redundancy.protect.preview.copy")}
								</th>
							</tr>
						</thead>
						<tbody>
							{preview.files.map((file) => (
								<tr key={file.file_id} className="border-t border-app-line">
									<td className="truncate p-2 text-ink" title={file.source}>
										{file.source}
									</td>
									<td className="p-2 text-right text-ink-dull">{formatBytes(file.size)}</td>
									<td className="p-2 text-ink-dull" title={file.destination}>
										<span className="block truncate">{file.destination}</span>
										{file.is_name_taken && (
											<span className="block text-status-warning">
												{t("redundancy.protect.preview.nameTaken")}
											</span>
										)}
									</td>
								</tr>
							))}
						</tbody>
					</table>
					{unlisted > 0 && (
						<p className="border-t border-app-line p-2 text-xs text-ink-dull">
							{files("more", unlisted)}
						</p>
					)}
				</div>
			)}

			{preview.blocked.map((group) => (
				<details
					key={group.problem}
					className="rounded-lg border border-app-line bg-app-box/50 p-3 text-xs text-ink-dull"
				>
					<summary className="cursor-pointer text-sm text-ink">
						{t("redundancy.protect.preview.blocked", {
							count: group.file_count,
							formattedCount: group.file_count.toLocaleString(),
							size: formatBytes(group.total_bytes),
							reason: t(`redundancy.protect.problem.${group.problem}`),
						})}
					</summary>
					<ul className="mt-2 max-h-48 space-y-1 overflow-auto">
						{group.files.map((file) => (
							<li key={file.file_id} className="truncate" title={file.path}>
								{file.path}
							</li>
						))}
						{group.file_count > group.files.length && (
							<li>{files("more", group.file_count - group.files.length)}</li>
						)}
					</ul>
				</details>
			))}
		</section>
	);
}
