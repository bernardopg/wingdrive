import React from "react";
import { Image } from "react-native";
import { useRouter } from "expo-router";
import { useNormalizedQuery } from "../../../client";
import { getDeviceIcon } from "@wingdrive/ts-client";
import { SettingsGroup, SettingsLink } from "../../../components/primitive";
import { deviceHref } from "../../network/usePeerActions";
import { imageSource } from "../../../utils/imageSource";

/**
 * How often the device list is read again. A device that connected before its row reached this
 * library by sync has no later change event, so its row stayed "Offline" until the app restarted.
 */
export const DEVICE_STATUS_REFRESH_MS = 5000;

export function DevicesGroup() {
	const router = useRouter();
	const { data: devices, isLoading } = useNormalizedQuery({
		query: "devices.list",
		input: {
			include_offline: true,
			include_details: false,
			show_paired: true,
		},
		resourceType: "device",
		refetchInterval: DEVICE_STATUS_REFRESH_MS,
	});

	if (isLoading || !devices || devices.length === 0) {
		return null;
	}

	return (
		<SettingsGroup header="Devices">
			{devices.map((device) => {
				const deviceIconSrc = getDeviceIcon(device);
				return (
					<SettingsLink
						key={device.id}
						icon={
							<Image
								source={imageSource(deviceIconSrc)}
								className="w-8 h-8"
								style={{ resizeMode: "contain" }}
							/>
						}
						label={device.name}
						description={
							device.is_current
								? "This device"
								: device.is_connected
									? "Online"
									: "Offline"
						}
						onLongPress={() => router.push(deviceHref(device.id))}
						onPress={() => {
							router.push({
								pathname: "/explorer",
								params: {
									type: "view",
									view: "device",
									id: device.id,
								},
							});
						}}
					/>
				);
			})}
		</SettingsGroup>
	);
}
