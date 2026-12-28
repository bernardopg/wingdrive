import { Desktop, DeviceMobile, HardDrives, Laptop, type Icon } from "phosphor-react-native";
import { useTranslation } from "react-i18next";
import { useCoreQuery } from "../../client";
import { ActionsSheet } from "../ActionsSheet";
import { localFile, useWingdropSend } from "./useWingdropSend";
import { useColors } from "../../theme/AppTheme";

/** The kinds a paired device reports; any other one is drawn as a desktop computer. */
const DEVICE_ICONS: Record<string, Icon | undefined> = {
	Mobile: DeviceMobile,
	Laptop,
	Server: HardDrives,
};

/** Asks which connected device gets a file or folder of this phone. */
export function SendToSheet({ path, name, onClose }: { path: string; name: string; onClose: () => void }) {
	const colors = useColors();
	const { t } = useTranslation("common");
	const { send } = useWingdropSend();
	const { data, error } = useCoreQuery("network.devices.list", { connectedOnly: true }, { refetchInterval: 5000 });
	const devices = [...(data?.devices ?? [])].sort((a, b) => a.name.localeCompare(b.name));
	const empty = data ? "No paired device is connected" : error ? error.message : "Loading";

	return (
		<ActionsSheet
			title={t("Send {{name}} to", { name })}
			note={devices.length === 0 ? empty : undefined}
			actions={devices.map((device) => {
				const DeviceIcon = DEVICE_ICONS[device.deviceType] ?? Desktop;
				return {
					key: device.id,
					label: device.name,
					icon: <DeviceIcon size={22} color={colors.symbol.DEFAULT} weight="bold" />,
					onPress: () => void send(device, [localFile(path)]),
				};
			})}
			onClose={onClose}
		/>
	);
}
