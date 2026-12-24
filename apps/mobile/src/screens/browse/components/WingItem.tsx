import React from "react";
import { Image } from "react-native";
import { useRouter } from "expo-router";
import type { WingItem as WingItemType, ItemType, WingPath } from "@wingdrive/ts-client";
import { SettingsLink } from "../../../components/primitive";
import FolderIcon from "@wingdrive/assets/icons/Folder.webp";
import { MagnifyingGlass, Clock, Heart, Folders, HardDrive, Tag } from "phosphor-react-native";
import { explorerPathHref } from "../../explorer/explorerRoute";

import {
	getItemLabel,
	getItemNavigation,
	isFavoritesItem,
	isFileKindsItem,
	isLocationItem,
	isOverviewItem,
	isPathItem,
	isRawLocation,
	isRecentsItem,
	isTagItem,
	isVolumeItem,
} from "./wingItemLogic";
import { useColors } from "../../../theme/AppTheme";
import type { Colors } from "../../../theme/palette";

// Get icon for item type
function getItemIcon(itemType: ItemType, colors: Colors): React.ReactNode {
	if (isOverviewItem(itemType)) {
		return <MagnifyingGlass size={20} color={colors.symbol.DEFAULT} weight="bold" />;
	}
	if (isRecentsItem(itemType)) {
		return <Clock size={20} color={colors.symbol.DEFAULT} weight="bold" />;
	}
	if (isFavoritesItem(itemType)) {
		return <Heart size={20} color={colors.symbol.DEFAULT} weight="bold" />;
	}
	if (isFileKindsItem(itemType)) {
		return <Folders size={20} color={colors.symbol.DEFAULT} weight="bold" />;
	}
	if (isLocationItem(itemType) || isPathItem(itemType)) {
		return (
			<Image
				source={FolderIcon}
				className="w-5 h-5"
				style={{ resizeMode: "contain" }}
			/>
		);
	}
	if (isVolumeItem(itemType)) {
		return <HardDrive size={20} color={colors.symbol.DEFAULT} weight="bold" />;
	}
	if (isTagItem(itemType)) {
		return <Tag size={20} color={colors.symbol.DEFAULT} weight="bold" />;
	}
	return (
		<Image
			source={FolderIcon}
			className="w-5 h-5"
			style={{ resizeMode: "contain" }}
		/>
	);
}

interface WingItemProps {
	item: WingItemType;
	/** `SettingsGroup` sets both. */
	isFirst?: boolean;
	isLast?: boolean;
}

export function WingItem({ item, ...position }: WingItemProps) {
	const colors = useColors();
	const router = useRouter();

	// Handle raw location (legacy format)
	if (isRawLocation(item)) {
		const rawItem = item as { name?: string; wing_path?: WingPath };
		const label = rawItem.name || "Unnamed Location";

		return (
			<SettingsLink
				{...position}
				icon={
					<Image
						source={FolderIcon}
						className="w-5 h-5"
						style={{ resizeMode: "contain" }}
					/>
				}
				label={label}
				onPress={() => {
					if (rawItem.wing_path) {
						router.push(explorerPathHref(rawItem.wing_path));
					}
				}}
			/>
		);
	}

	// Normal wing item
	const itemType = item.item_type;
	const icon = getItemIcon(itemType, colors);
	const label = getItemLabel(itemType, item.resolved_file);
	const navigation = getItemNavigation(itemType, item.resolved_file?.wing_path);

	// Handle volume items specially
	if (isVolumeItem(itemType)) {
		// Volumes are handled by VolumesGroup component
		return null;
	}

	if (!navigation) {
		return null;
	}

	return (
		<SettingsLink
			{...position}
			icon={icon}
			label={label}
			onPress={() => {
				router.push(navigation);
			}}
		/>
	);
}
