import type { Value as JsonValue, ExtendedJobListItem, GenericProgress } from "@wingdrive/ts-client";
import { i18n } from "../../i18n";

// Re-export for backwards compatibility
export type JobListItem = ExtendedJobListItem;
export type { GenericProgress };

export const JOB_STATUS_COLORS = {
  running: "rgb(0, 122, 255)",
  completed: "rgb(52, 199, 89)",
  failed: "rgb(255, 59, 48)",
  paused: "rgb(255, 149, 0)",
  queued: "rgba(255, 255, 255, 0.5)",
  cancelled: "rgb(255, 59, 48)",
} as const;

export const CARD_HEIGHT = 72; // px
export const STATUS_DOT_SIZE = 8; // px
export const PROGRESS_BAR_HEIGHT = 12; // px

/**
 * Extracts a meaningful display name from the job's action context
 */
export function getJobDisplayName(job: JobListItem): string {
  if (!job.action_context?.action_type) {
    // Fallback to capitalizing job name
    if (job.name === "indexer") {
      return i18n.t("dialogs:jobs.indexing");
    }
    if (job.name === "thumbnail_generation") {
      return i18n.t("dialogs:jobs.generatingThumbnails");
    }
    return job.name.split("_").map(word =>
      word.charAt(0).toUpperCase() + word.slice(1)
    ).join(" ");
  }

  const { action_type, action_input } = job.action_context;

  try {
    switch (action_type) {
      case "locations.add": {
        const path = extractPath(action_input);
        if (path) {
          // Show full path with ~ for home directory
          const homePath = path.replace(/^\/Users\/[^/]+/, "~");
          return i18n.t("dialogs:jobs.addedLocation", { path: homePath });
        }
        break;
      }
      case "files.copy": {
        const source = extractSourcePath(action_input);
        if (source) {
          const fileName = source.split(/[\\/]/).pop() || source;
          return i18n.t("dialogs:jobs.copyingFile", { name: fileName });
        }
        break;
      }
      case "files.move": {
        const source = extractSourcePath(action_input);
        if (source) {
          const fileName = source.split(/[\\/]/).pop() || source;
          return i18n.t("dialogs:jobs.movingFile", { name: fileName });
        }
        break;
      }
      case "files.delete": {
        const target = extractTargetPath(action_input);
        if (target) {
          const fileName = target.split(/[\\/]/).pop() || target;
          return i18n.t("dialogs:jobs.deletingFile", { name: fileName });
        }
        break;
      }
      case "media.thumbnail":
        return i18n.t("dialogs:jobs.generatingThumbnails");
      case "media.extract":
        return i18n.t("dialogs:jobs.extractingMedia");
      case "indexing.start":
        return i18n.t("dialogs:jobs.indexingLocation");
      case "volumes.index": {
        // This is an ephemeral browse-cache scan (no database persistence), not real
        // library indexing -- label it distinctly so it isn't mistaken for a location
        // being added to the library (which is what populates stats and File Kinds).
        const context = job.action_context?.context as Record<string, unknown> | null;
        const volumeName = context?.volume_name;
        if (volumeName && typeof volumeName === 'string') {
          return i18n.t("dialogs:jobs.scanningNamedVolume", { name: volumeName });
        }
        return i18n.t("dialogs:jobs.scanningVolume");
      }
      default: {
        // Capitalize and format action type
        return action_type
          .split(".")
          .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
          .join(" ");
      }
    }
  } catch (error) {
    console.warn("Failed to extract display name from action context:", error);
  }

  return job.name;
}

/**
 * Gets the subtext to display below the job title
 */
export function getJobSubtext(job: JobListItem): string {
  switch (job.status) {
    case "running": {
      // Use rich metadata from JobProgress events if available
      if (job.status_message) return job.status_message;
      if (job.current_phase) return job.current_phase;
      if (job.current_path) {
        const pathStr = typeof job.current_path === 'string'
          ? job.current_path
          : JSON.stringify(job.current_path);
        return pathStr;
      }
      return (job.progress ?? 0) > 0 ? `${Math.round((job.progress ?? 0) * 100)}%` : i18n.t("dialogs:jobs.processing");
    }
    case "completed":
      return i18n.t("dialogs:jobs.completed");
    case "failed":
      return i18n.t("dialogs:jobs.jobFailed");
    case "queued":
      return i18n.t("dialogs:jobs.waitingToStart");
    case "paused":
      return i18n.t("dialogs:jobs.paused");
    case "cancelled":
      return i18n.t("dialogs:jobs.cancelled");
    default:
      return "";
  }
}

/**
 * Gets the status badge text (shown on the right side)
 */
export function getStatusBadge(job: JobListItem): string {
  switch (job.status) {
    case "running":
      return `${Math.round((job.progress ?? 0) * 100)}%`;
    case "completed":
      return i18n.t("dialogs:jobs.completed");
    case "failed":
      return i18n.t("dialogs:jobs.failed");
    case "paused":
      return i18n.t("dialogs:jobs.paused");
    case "queued":
      return i18n.t("dialogs:jobs.queued");
    case "cancelled":
      return i18n.t("dialogs:jobs.cancelled");
    default:
      return "";
  }
}

/**
 * Formats duration in milliseconds to human-readable string
 */
export function formatDuration(ms: number): string {
  if (ms > 0 && ms < 1000) return i18n.t("dialogs:jobs.lessThanSecond");
  const seconds = Math.floor(ms / 1000);
  const minutes = Math.floor(seconds / 60);
  const hours = Math.floor(minutes / 60);

  if (hours > 0) {
    return i18n.t("dialogs:jobs.durationHours", { hours, minutes: minutes % 60 });
  }
  if (minutes > 0) {
    return i18n.t("dialogs:jobs.durationMinutes", { minutes, seconds: seconds % 60 });
  }
  return i18n.t("dialogs:jobs.durationSeconds", { seconds });
}

/**
 * Formats a date to time ago (e.g., "2m ago", "1h ago")
 */
export function timeAgo(date: string | Date | undefined): string {
  if (!date) return "—";

  const now = new Date();
  const past = typeof date === "string" ? new Date(date) : date;

  // Check if date is valid
  if (isNaN(past.getTime())) return "—";

  const diffMs = now.getTime() - past.getTime();
  const diffSeconds = Math.floor(diffMs / 1000);
  const diffMinutes = Math.floor(diffSeconds / 60);
  const diffHours = Math.floor(diffMinutes / 60);
  const diffDays = Math.floor(diffHours / 24);

  if (diffDays > 0) return i18n.t("dialogs:jobs.daysAgo", { days: diffDays });
  if (diffHours > 0) return i18n.t("dialogs:jobs.hoursAgo", { hours: diffHours });
  if (diffMinutes > 0) return i18n.t("dialogs:jobs.minutesAgo", { minutes: diffMinutes });
  return i18n.t("dialogs:jobs.justNow");
}

// Helper functions to extract paths from JsonValue
function extractPath(input: JsonValue): string | null {
  if (typeof input === "object" && input !== null && "path" in input) {
    const path = input.path;
    // Handle Physical path: { Physical: { device_slug: "...", path: "..." } }
    if (typeof path === "object" && path !== null && "Physical" in path) {
      const physical = path.Physical;
      if (typeof physical === "object" && physical !== null && "path" in physical) {
        return String(physical.path);
      }
    }
    // Handle Local path: { Local: { path: "..." } }
    if (typeof path === "object" && path !== null && "Local" in path) {
      const local = path.Local;
      if (typeof local === "object" && local !== null && "path" in local) {
        return String(local.path);
      }
    }
    // Handle direct string path
    if (typeof path === "string") {
      return path;
    }
  }
  return null;
}

function extractSourcePath(input: JsonValue): string | null {
  if (typeof input === "object" && input !== null && "source" in input) {
    return String(input.source);
  }
  if (typeof input === "object" && input !== null && "sources" in input) {
    const sources = input.sources;
    if (
      typeof sources === "object" &&
      sources !== null &&
      "paths" in sources &&
      Array.isArray(sources.paths) &&
      sources.paths.length > 0
    ) {
      const firstPath = sources.paths[0];
      if (
        typeof firstPath === "object" &&
        firstPath !== null &&
        "Local" in firstPath
      ) {
        const local = firstPath.Local;
        if (typeof local === "object" && local !== null && "path" in local) {
          return String(local.path);
        }
      }
    }
  }
  return null;
}

function extractTargetPath(input: JsonValue): string | null {
  if (typeof input === "object" && input !== null && "target" in input) {
    return String(input.target);
  }
  if (typeof input === "object" && input !== null && "targets" in input) {
    const targets = input.targets;
    if (
      typeof targets === "object" &&
      targets !== null &&
      "paths" in targets &&
      Array.isArray(targets.paths) &&
      targets.paths.length > 0
    ) {
      return String(targets.paths[0]);
    }
  }
  return null;
}
