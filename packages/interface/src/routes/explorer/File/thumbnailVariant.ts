import type {Sidecar} from '@wingdrive/ts-client';

/**
 * Longest edge in pixels of the 1x variant of each thumbnail family.
 * Mirrors `ThumbnailVariants` in `core/src/ops/media/thumbnail/config.rs`.
 */
const FAMILY_PIXELS: Record<string, number> = {icon: 128, grid: 256, detail: 1024};

/**
 * Longest edge in pixels of a thumbnail variant such as `grid@2x` or `detail@1x`.
 *
 * The number in the name is a scale factor, not a size: `grid@2x` is 512 pixels and
 * `detail@1x` is 1024. A variant of an unknown family reads its own number, and 0 when
 * it has none, so it sorts below every known variant.
 */
export function thumbnailPixels(variant: string): number {
	const scaled = /^([a-z]+)@(\d+)x$/.exec(variant);
	if (scaled) {
		const base = FAMILY_PIXELS[scaled[1]!];
		if (base !== undefined) return base * Number(scaled[2]);
	}
	const digits = variant.replace(/\D/g, '');
	return digits ? Number(digits) : 0;
}

const thumbnailsOf = (sidecars: Sidecar[] | null | undefined) =>
	(sidecars ?? []).filter((sidecar) => sidecar.kind === 'thumb');

/** The thumbnail with the most pixels, or null when the file has none. */
export function largestThumbnail(sidecars: Sidecar[] | null | undefined): Sidecar | null {
	let best: Sidecar | null = null;
	for (const sidecar of thumbnailsOf(sidecars)) {
		if (!best || thumbnailPixels(sidecar.variant) > thumbnailPixels(best.variant)) best = sidecar;
	}
	return best;
}

/**
 * The smallest thumbnail that still covers `targetSize` pixels, so a small icon does
 * not download a detail image. Falls back to the largest one when none is big enough.
 */
export function thumbnailFor(sidecars: Sidecar[] | null | undefined, targetSize: number): Sidecar | null {
	let best: Sidecar | null = null;
	for (const sidecar of thumbnailsOf(sidecars)) {
		const pixels = thumbnailPixels(sidecar.variant);
		if (pixels < targetSize) continue;
		if (!best || pixels < thumbnailPixels(best.variant)) best = sidecar;
	}
	return best ?? largestThumbnail(sidecars);
}
