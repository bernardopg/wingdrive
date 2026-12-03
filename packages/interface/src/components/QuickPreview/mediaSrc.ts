import type {Platform} from "../../contexts/PlatformContext";

/**
 * The loopback stream is readable under the WebView connection policy and by
 * the platform media stack. Other platforms can fall back to their asset URL.
 */
export async function resolveMediaSrc(
	platform: Pick<Platform, "getMediaSrc" | "convertFileSrc">,
	physicalPath: string,
): Promise<string | null> {
	if (platform.getMediaSrc) {
		try {
			return await platform.getMediaSrc(physicalPath);
		} catch (error) {
			console.error("[media] streaming URL unavailable, falling back", error);
		}
	}

	return platform.convertFileSrc?.(physicalPath) ?? null;
}
