import type { ProtectTarget } from "@wingdrive/ts-client";
import { useId } from "react";
import { useTranslation } from "../../../i18n";
import { formatBytes } from "../status";

interface ProtectTargetsProps {
	targets: ProtectTarget[];
	/** Path of the chosen folder. */
	chosen: string | null;
	onChoose: (path: string) => void;
}

/** The locations of this device as places for copies. One that cannot be used says why. */
export function ProtectTargets({ targets, chosen, onChoose }: ProtectTargetsProps) {
	const { t } = useTranslation("navigation");
	const group = useId();

	return (
		<fieldset>
			<legend className="mb-1 text-sm font-medium text-ink">
				{t("redundancy.protect.target.title")}
			</legend>
			<p className="mb-2 text-xs text-ink-dull">{t("redundancy.protect.target.hint")}</p>
			<div className="space-y-2">
				{targets.map((target) => (
					<label
						key={target.location_id}
						className={`flex items-start gap-3 rounded-lg border p-3 ${
							chosen === target.path && !target.problem
								? "border-accent bg-app-selected"
								: "border-app-line bg-app-box/50"
						} ${target.problem ? "" : "hover:bg-app-hover"}`}
					>
						<input
							type="radio"
							name={group}
							className="mt-0.5 accent-accent"
							checked={chosen === target.path && !target.problem}
							disabled={!!target.problem}
							onChange={() => onChoose(target.path)}
						/>
						<span className="min-w-0 flex-1">
							<span className="block truncate text-sm font-medium text-ink">
								{target.name}
							</span>
							<span className="block truncate text-xs text-ink-dull">{target.path}</span>
							{target.problem && (
								<span className="mt-1 block text-xs text-status-warning">
									{t(`redundancy.protect.targetProblem.${target.problem}`)}
								</span>
							)}
						</span>
						<span className="max-w-[40%] shrink-0 text-right text-xs text-ink-dull">
							<span className="block truncate" title={target.volume_name ?? undefined}>
								{target.volume_name}
							</span>
							{target.available_bytes != null &&
								t("redundancy.protect.target.free", {
									size: formatBytes(target.available_bytes),
								})}
						</span>
					</label>
				))}
			</div>
		</fieldset>
	);
}
