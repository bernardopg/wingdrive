import { WarningCircle, WifiHigh, WifiSlashIcon } from "@phosphor-icons/react";
import { useNormalizedQuery, getDeviceIcon } from "../../contexts/WingDriveContext";
import { targetToUrl, useExplorer } from "../../routes/explorer/context";
import { WingItem } from "./WingItem";
import { SortableDynamicList } from "./SortableDynamicList";
import { GroupHeader } from "./GroupHeader";
import type { ListLibraryDevicesInput, Device } from "@wingdrive/ts-client";
import { useTranslation } from "../../i18n";
import { DeviceMenuButton } from "../Devices/DeviceMenuButton";
import { pairAgain } from "../Devices/pairAgain";
import { useDeviceActions } from "../Devices/useDeviceActions";
import { usePairings } from "../Devices/usePairings";

interface DevicesGroupProps {
	groupId: string;
	isCollapsed: boolean;
	onToggle: () => void;
	sortableAttributes?: any;
	sortableListeners?: any;
}

export function DevicesGroup({
	groupId,
	isCollapsed,
	onToggle,
	sortableAttributes,
	sortableListeners,
}: DevicesGroupProps) {
const { t } = useTranslation("navigation");
	const { navigateToView, loadPreferencesForWingItem } = useExplorer();

	// Use normalized query for automatic updates when device events are emitted
	const { data: devices, isLoading } = useNormalizedQuery<
		ListLibraryDevicesInput,
		Device[]
	>({
		query: "devices.list",
		input: {
			include_offline: true,
			include_details: false,
			show_paired: true,
		},
		resourceType: "device",
	});

	const actions = useDeviceActions();
	const { callers } = usePairings();

	return (
		<div>
			<GroupHeader
				label={t("sidebar.devices")}
				isCollapsed={isCollapsed}
				onToggle={onToggle}
				sortableAttributes={sortableAttributes}
				sortableListeners={sortableListeners}
			/>

			{/* Items */}
			{!isCollapsed && (
				<div className="space-y-0.5">
					{isLoading ? (
						<div className="px-2 py-1 text-xs text-sidebar-ink-faint">
							{t("common.loading")}
						</div>
					) : !devices || devices.length === 0 ? (
						<div className="px-2 py-1 text-xs text-sidebar-ink-faint">
							{t("devices.empty")}
						</div>
					) : (
						<SortableDynamicList groupId={groupId} items={devices} label={(device) => device.name}>
						{(device, index) => {
							// Create a minimal WingItem structure for the device
							const isForgotten = !device.is_current && actions.isForgottenBy(device.id);
							const deviceItem = {
								id: device.id,
								item_type: "Overview" as const,
							};

							return (
								<WingItem
									key={device.id}
									item={deviceItem as any}
									customIcon={getDeviceIcon(device)}
									customLabel={device.name}
									onClick={() => {
										loadPreferencesForWingItem(`device:${device.id}`);
										navigateToView("device", device.id);
									}}
									tabRoute={targetToUrl({ type: "view", view: "device", id: device.id })}
									onContextMenu={actions.onContextMenu(device)}
									allowInsertion={false}
									isLastItem={index === devices.length - 1}
									className="text-sidebar-ink-dull"
									rightComponent={
										<div className="flex items-center gap-1">
											{isForgotten && (
												<WarningCircle
													size={12}
													weight="fill"
													className="text-status-error"
													aria-label={t("devices.forgotten", { name: device.name })}
												/>
											)}
											{!device.is_current && !isForgotten &&
												!device.is_connected && (
													<WifiSlashIcon
														size={12}
														weight="bold"
														className="text-ink-dull"
													/>
												)}
											{!device.is_current && !isForgotten &&
												device.is_connected && (
													<WifiHigh
														size={12}
														weight="bold"
														className="text-accent"
													/>
												)}
										</div>
									}
									rightAction={
										!device.is_current && (
											<DeviceMenuButton
												name={device.name}
												onClick={actions.onMenuButton(device)}
												className="text-sidebar-ink-faint hover:text-sidebar-ink hover:bg-sidebar-selected/20"
											/>
										)
									}
								/>
							);
						}}
						</SortableDynamicList>
					)}
					{callers.map((caller) => (
						<button
							key={caller.nodeId}
							type="button"
							title={t("devices.caller", { name: caller.name })}
							onClick={() => pairAgain(caller.name, true)}
							className="text-sidebar-ink-dull hover:bg-sidebar-selected/20 focus-visible:ring-accent flex w-full items-center gap-2 rounded-md px-2 py-1 text-left text-xs outline-none focus-visible:ring-2"
						>
							<WarningCircle size={14} weight="fill" className="text-status-error shrink-0" aria-hidden="true" />
							<span className="min-w-0 flex-1 truncate">{caller.name}</span>
							<span className="shrink-0">{t("devices.forgottenBadge")}</span>
						</button>
					))}
				</div>
			)}
		</div>
	);
}
