import React from "react";
import { Image } from "react-native";
import { useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { getDeviceIcon } from "@wingdrive/ts-client";
import { SettingsGroup, SettingsLink } from "../../../components/primitive";
import { useNetworkPeers } from "../../network/useNetworkPeers";
import { deviceHref } from "../../network/usePeerActions";
import { imageSource } from "../../../utils/imageSource";

export function DevicesGroup() {
	const router = useRouter();
	const { t } = useTranslation("common");
	const { peers } = useNetworkPeers();
	const devices = peers.flatMap(({ device, status }) => (device ? [{ device, status }] : []));

	if (devices.length === 0) {
		return null;
	}

	return (
		<SettingsGroup header="Devices">
			{devices.map(({ device, status }) => {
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
						description={t(status.key, { ...status.values })}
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
