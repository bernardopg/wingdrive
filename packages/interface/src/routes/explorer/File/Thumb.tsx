import { thumbnailFor } from "./thumbnailVariant";
import { useState, memo } from "react";
import clsx from "clsx";
import { getIcon, getBeardedIcon } from "@wingdrive/assets/util";
// @ts-expect-error - Vite glob import, resolved at build time
import { beardedIconUrls } from "@wingdrive/assets/svgs/ext/Extras/urls";
import type { File } from "@wingdrive/ts-client";
import { ThumbstripScrubber } from "./ThumbstripScrubber";
import { getFileKindForIcon, getVirtualMetadata, getContentKind } from "@wingdrive/ts-client";
import { useServer } from "../../../contexts/ServerContext";
import { useIsDarkTheme } from "../../../hooks/useTheme";
import { toLightIcon } from "@wingdrive/assets/util";

interface ThumbProps {
  file: File;
  size?: number;
  className?: string;
  frameClassName?: string; // Custom frame styling (border, radius, bg)
  iconScale?: number; // Scale factor for fallback icon (0-1, default 1)
  squareMode?: boolean; // Whether thumbnail is cropped to square (media view) or maintains aspect ratio
}

// Global caches of thumbnail URLs that loaded or failed (survive component unmount/remount)
const thumbLoadedCache = new Map<string, boolean>();
const thumbErrorCache = new Map<string, boolean>();

export const Thumb = memo(function Thumb({
  file,
  size = 100,
  className,
  frameClassName,
  iconScale = 1,
  squareMode = false,
}: ThumbProps) {
  const isDark = useIsDarkTheme();
  const { buildSidecarUrl, buildThumbUrl } = useServer();

  // The source that loaded or failed last. Kept per URL, not per file: a file
  // first tries the desktop host's on-demand render and switches to its
  // sidecar once the thumbnail job writes one. A failure cached per file hid
  // that sidecar until the app restarted, which left video and PDF thumbnails
  // as icons after a new location was added.
  const [loadedSrc, setLoadedSrc] = useState<string | null>(null);
  const [failedSrc, setFailedSrc] = useState<string | null>(null);

  const iconSize = size * iconScale;

  // Check for virtual file icon override
  const virtualMetadata = getVirtualMetadata(file);
  // Bundlers on the web resolve icon imports to URLs; numbers only occur under Metro.
  const iconOverride =
    typeof virtualMetadata?.iconUrl === "string" ? virtualMetadata.iconUrl : undefined;

  // Check if this is a video with thumbstrip sidecar
  const isVideo = getContentKind(file) === "video";
  const hasThumbstrip = file.sidecars?.some((s) => s.kind === "thumbstrip");

  // Get appropriate thumbnail URL from sidecars based on size
  const getThumbnailUrl = (targetSize: number) => {
    // Need content_identity to build sidecar URL
    if (!file.content_identity?.uuid) {
      return null;
    }

    const thumbnail = thumbnailFor(file.sidecars, targetSize);
    if (!thumbnail) {
      return null;
    }

    return buildSidecarUrl(
      file.content_identity.uuid,
      thumbnail.kind,
      thumbnail.variant,
      thumbnail.format,
    );
  };

  // Get content kind for icon resolution
  const contentKind = getContentKind(file);

  // Unindexed media has no sidecar yet; the desktop host renders one on demand.
  const physicalPath =
    typeof file.wing_path === "object" && "Physical" in file.wing_path
      ? file.wing_path.Physical.path
      : null;
  const thumbnailSrc =
    getThumbnailUrl(size) ??
    ((contentKind === "image" ||
      contentKind === "video" ||
      file.extension?.toLowerCase() === "pdf") &&
    physicalPath
      ? buildThumbUrl(physicalPath, size)
      : null);
  const thumbLoaded =
    thumbnailSrc !== null &&
    (loadedSrc === thumbnailSrc || thumbLoadedCache.has(thumbnailSrc));
  const thumbError =
    thumbnailSrc !== null &&
    (failedSrc === thumbnailSrc || thumbErrorCache.has(thumbnailSrc));
  const kindCapitalized = getFileKindForIcon(file);

  // Use icon override from virtual files (devices, volumes), otherwise use default icon logic
  const icon =
    (iconOverride && (isDark ? iconOverride : toLightIcon(iconOverride))) ||
    getIcon(
      kindCapitalized,
      isDark,
      file.extension,
      file.kind === "Directory",
    );

  // Check if using generic Document icon (not a WingDrive variant like Document_pdf)
  const genericDocumentIcon = getIcon("Document", isDark, null, false);
  const isUsingGenericIcon = icon === genericDocumentIcon;

  // Get bearded icon for extension overlay
  const beardedIconName = getBeardedIcon(file.extension, file.name);
  const beardedIconUrl = beardedIconName
    ? beardedIconUrls[beardedIconName]
    : null;

  // Below 60px, show only bearded icon at full size; above, show as overlay at 40%
  const smallIconThreshold = 60;
  const isSmallIcon = size < smallIconThreshold;
  const badgeSize = isSmallIcon ? iconSize : iconSize * 0.4;

  // Only show bearded badge if using generic Document icon (not WingDrive variants)
  const showBeardedBadge =
    beardedIconUrl &&
    file.kind === "File" &&
    isUsingGenericIcon &&
    (contentKind === "code" ||
      contentKind === "document" ||
      contentKind === "config");

  // Scale border radius with size (8% of size, clamped between 2px and 8px)
  const borderRadius = Math.min(8, Math.max(2, size * 0.08));

  return (
    <div
      className={clsx(
        "relative pointer-events-none flex shrink-0 grow-0 items-center justify-center",
        className,
      )}
      style={{
        width: size,
        height: size,
        minWidth: size,
        minHeight: size,
        maxWidth: size,
        maxHeight: size,
      }}
    >
      {/* Always show icon first (instant), then thumbnail loads over it */}
      {/* Hide document icon if small and showing bearded badge */}
      {!(isSmallIcon && showBeardedBadge) && (
        <img
          src={icon}
          alt=""
          className={clsx(
            "object-contain transition-opacity",
            // Only hide icon if we actually have a thumbnail that loaded
            thumbLoaded && thumbnailSrc && "opacity-0",
          )}
          style={{
            width: iconSize,
            height: iconSize,
            maxWidth: "100%",
            maxHeight: "100%",
          }}
        />
      )}

      {/* Load thumbnail if available */}
      {thumbnailSrc && !thumbError && (
        <img
          src={thumbnailSrc}
          alt={file.name}
          className={clsx(
            "absolute inset-0 m-auto max-h-full max-w-full object-contain transition-opacity",
            // Default frame styling (can be overridden)
            frameClassName || "border border-app-line/50 bg-app-box/30",
            !thumbLoaded && "opacity-0",
          )}
          style={frameClassName ? undefined : { borderRadius: `${borderRadius}px` }}
          onLoad={() => {
            thumbLoadedCache.set(thumbnailSrc, true);
            setLoadedSrc(thumbnailSrc);
          }}
          onError={() => {
            thumbErrorCache.set(thumbnailSrc, true);
            setFailedSrc(thumbnailSrc);
          }}
        />
      )}

      {/* Bearded icon badge overlay (centered, slightly toward bottom) */}
      {showBeardedBadge && beardedIconUrl && (
        <img
          src={beardedIconUrl}
          alt=""
          className="absolute left-1/2 top-[55%] -translate-x-1/2 -translate-y-1/2"
          style={{
            width: badgeSize,
            height: badgeSize,
          }}
        />
      )}

      {/* Thumbstrip scrubber overlay (for videos with thumbstrips) */}
      {isVideo && hasThumbstrip && thumbLoaded && (
        <ThumbstripScrubber file={file} size={size} squareMode={squareMode} />
      )}
    </div>
  );
});

export function Icon({
  file,
  size = 24,
  className,
}: {
  file: File;
  size?: number;
  className?: string;
}) {
  const isDark = useIsDarkTheme();
  // Check for virtual file icon override
  const virtualMetadata = getVirtualMetadata(file);
  // Bundlers on the web resolve icon imports to URLs; numbers only occur under Metro.
  const iconOverride =
    typeof virtualMetadata?.iconUrl === "string" ? virtualMetadata.iconUrl : undefined;

  // Get content kind for icon resolution
  const kindCapitalized = getFileKindForIcon(file);

  // Use icon override from virtual files (devices, volumes), otherwise use default icon logic
  const icon =
    (iconOverride && (isDark ? iconOverride : toLightIcon(iconOverride))) ||
    getIcon(
      kindCapitalized,
      isDark,
      file.extension,
      file.kind === "Directory",
    );

  return (
    <img
      src={icon}
      alt=""
      className={className}
      style={{ width: size, height: size }}
    />
  );
}