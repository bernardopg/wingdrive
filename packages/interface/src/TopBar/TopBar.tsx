import { memo } from "react";
import { TopBarSection } from "./Section";
import { useOverflowCalculation } from "./useOverflowCalculation";

interface TopBarProps {
	sidebarWidth?: number;
	inspectorWidth?: number;
	isPreviewActive?: boolean;
	/** True where macOS draws its window buttons over this bar when no sidebar is beside it. */
	holdsWindowButtons?: boolean;
}

/** Space the macOS window buttons take at the left edge of the window. */
const MACOS_WINDOW_BUTTONS_WIDTH = 90;

function isMacOS() {
	return typeof navigator !== 'undefined' &&
		(navigator.platform.toLowerCase().includes('mac') || navigator.userAgent.includes('Mac'));
}

export const TopBar = memo(function TopBar({
	sidebarWidth = 0,
	inspectorWidth = 0,
	holdsWindowButtons = false
}: TopBarProps) {
	const leftPadding = holdsWindowButtons && sidebarWidth === 0 && isMacOS() ? MACOS_WINDOW_BUTTONS_WIDTH : 0;
	const containerRef = useOverflowCalculation(leftPadding);

	return (
		<div
			className="absolute top-0 z-[60] h-12 @container/toolbar"
			data-tauri-drag-region
			style={{
				left: sidebarWidth,
				right: inspectorWidth,
			}}
		>
			<div
				ref={containerRef}
				className="relative flex items-center h-full px-3 gap-3 overflow-hidden @max-[720px]/toolbar:has-[[data-search-open]]:[&_[data-path-item]]:hidden"
				data-tauri-drag-region
				style={{
					paddingLeft: leftPadding ? `${leftPadding}px` : undefined,
				}}
			>
				<TopBarSection position="left" />
				<TopBarSection position="center" />
				<TopBarSection position="right" />
			</div>
		</div>
	);
});