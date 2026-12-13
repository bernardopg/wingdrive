import { toast } from "@wingdrive/primitives";
import type { Location, RecoverySettings } from "@wingdrive/ts-client";
import { useLibraryMutation, useLibraryQuery } from "../../../contexts/WingDriveContext";
import { useTranslation } from "../../../i18n";

export function LocationServices({ location }: { location: Pick<Location, "id" | "wing_path"> }) {
	const { t } = useTranslation("inspector");
	const input = { location_id: location.id };
	const query = useLibraryQuery(
		{ type: "locations.getServiceSettings", input },
		{ retry: false, refetchInterval: 5000 },
	);
	const update = useLibraryMutation("locations.updateServiceSettings");
	const trigger = useLibraryMutation("locations.triggerStaleDetection");
	const pairs = useLibraryQuery({ type: "cloud_sync.list", input: {} });
	const sync = useLibraryMutation("cloud_sync.update");
	const state = query.data;
	if (!state) {
		return <p className="p-3 text-xs text-ink-dull">{query.isLoading ? t("recovery.loading") : t("recovery.unavailable")}</p>;
	}
	const cfg = state.settings;
	const busy = update.isPending || trigger.isPending || state.status === "running";
	const act = async (action: () => Promise<unknown>) => {
		try {
			await action();
			await query.refetch();
		} catch {
			toast.error(t("recovery.failed"));
		}
	};
	const save = (patch: Partial<RecoverySettings>) =>
		void act(() => update.mutateAsync({ ...input, settings: { ...cfg, ...patch } }));
	const number = (key: "debounce_ms" | "interval_secs" | "offline_secs", min: number, max: number) => (
		<label className="flex items-center justify-between gap-2">
			{t(`recovery.${key}`)}
			<input key={cfg[key]} className="w-24 rounded border border-app-line bg-app-box px-2 py-1 text-right tabular-nums"
				type="number" min={min} max={max} required disabled={busy} defaultValue={cfg[key]}
				onKeyDown={(event) => { if (event.key === "Enter") event.currentTarget.blur(); }}
				onBlur={({ currentTarget: field }) => {
					if (!field.reportValidity()) field.value = String(cfg[key]);
					else if (field.valueAsNumber !== cfg[key]) save({ [key]: field.valueAsNumber });
				}} />
		</label>
	);
	const total = (state.scanned ?? 0) + (state.pruned ?? 0);
	const path = "Physical" in location.wing_path ? location.wing_path.Physical.path : null;
	const linked = pairs.data?.filter((pair) => pair.local_path === path) ?? [];
	return (
		<div className="space-y-4 p-3 text-xs text-ink">
			<fieldset className="space-y-2" disabled={busy}>
				<label className="flex items-center gap-2 font-medium">
					<input type="checkbox" checked={cfg.watcher_enabled} onChange={(e) => save({ watcher_enabled: e.target.checked })} />
					{t("recovery.watcher")}
				</label>
				<p className="text-ink-dull">{state.watching ? t("recovery.active") : t("recovery.stopped")}</p>
				{cfg.watcher_enabled && number("debounce_ms", 10, 5000)}
			</fieldset>
			<fieldset className="space-y-2 border-t border-app-line pt-3" disabled={busy}>
				<label className="flex items-center gap-2 font-medium">
					<input type="checkbox" checked={cfg.recovery_enabled} onChange={(e) => save({ recovery_enabled: e.target.checked })} />
					{t("recovery.automatic")}
				</label>
				{!state.service_enabled && <p className="text-ink-dull">{t("recovery.globalOff")}</p>}
				{cfg.recovery_enabled && <>
					{number("interval_secs", 60, 2592000)}
					{number("offline_secs", 0, 2592000)}
				</>}
				<div role="status" className="space-y-1 text-ink-dull">
					<p>{state.status ? t(`recovery.state.${state.status}`, { defaultValue: t("recovery.state.unknown") }) : t("recovery.never")}</p>
					{total > 0 && <p>{t("recovery.pruned", { percent: Math.round(100 * (state.pruned ?? 0) / total), total })}</p>}
				</div>
				{state.needs_confirmation && <p>{t("recovery.confirm")}</p>}
				<button type="button" className="w-full rounded-md border border-app-line bg-app-box px-2 py-1.5 hover:bg-app-hover disabled:opacity-50"
					onClick={() => void act(async () => {
						await trigger.mutateAsync(input);
						toast.success(t("recovery.queued"));
					})}>{t("recovery.run")}</button>
			</fieldset>
			<div className="space-y-2 border-t border-app-line pt-3">
				<p className="font-medium">{t("recovery.sync")}</p>
				{!linked.length && <p className="text-ink-dull">{pairs.isError ? t("recovery.unavailable") : pairs.isLoading ? t("recovery.loading") : t("recovery.noPairs")}</p>}
				{linked.map((pair) => (
					<label key={pair.id} className="flex items-center gap-2">
						<input type="checkbox" checked={pair.enabled} disabled={sync.isPending}
							onChange={(e) => {
								const enabled = e.target.checked;
								void act(async () => {
									await sync.mutateAsync({ id: pair.id, enabled, name: null, mode: null, interval_minutes: null, propagate_deletes: null });
									await pairs.refetch();
								});
							}} />
						{pair.name}
					</label>
				))}
			</div>
		</div>
	);
}
