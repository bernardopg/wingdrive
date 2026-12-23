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

/** The job that offers files to a paired device and then sends them. */
export const WINGDROP_SEND = "wingdrop_send";

/**
 * Whether a Wingdrop still waits for the other device to accept. Its progress is zero for
 * up to five minutes then, which is no sign of a stuck transfer. A reloaded job list has no
 * phase until the next progress report, so zero alone counts as well.
 */
export function isAwaitingAcceptance(job: Pick<JobListItem, "name" | "status" | "progress" | "current_phase">): boolean {
  if (job.name !== WINGDROP_SEND || job.status !== "running") return false;
  return job.current_phase ? job.current_phase === "Waiting" : !job.progress;
}

/** The core words these messages in English: "Waiting for X to accept", "photo.jpg to X". */
function wingdropMessage(job: JobListItem): string | undefined {
  if (job.name !== WINGDROP_SEND) return;
  if (isAwaitingAcceptance(job)) {
    const name = job.status_message?.match(/^Waiting for (.+) to accept$/)?.[1];
    return name
      ? i18n.t("dialogs:wingdrop.waitingFor", { name })
      : i18n.t("dialogs:wingdrop.waitingForDevice");
  }
  const [, file, name] = job.status_message?.match(/^(.+) to (.+)$/) ?? [];
  return file && name ? i18n.t("dialogs:jobs.wingdropSending", { file, name }) : i18n.t("dialogs:wingdrop.sending");
}

/**
 * Name of a job that carries no action context: jobs started by the daemon itself, and jobs
 * recorded before their action passed one.
 */
function getJobFallbackName(name: string): string {
  switch (name) {
    case "indexer":
      return i18n.t("dialogs:jobs.indexing");
    case "thumbnail_generation":
      return i18n.t("dialogs:jobs.generatingThumbnails");
    case "file_copy":
      return i18n.t("dialogs:jobs.copyingFiles");
    case "cloud_sync":
      return i18n.t("dialogs:jobs.cloudSync");
    case "delete_files":
      return i18n.t("dialogs:jobs.deletingFiles");
    case WINGDROP_SEND:
      return i18n.t("dialogs:jobs.wingdropSend");
    default:
      return name
        .split("_")
        .map((word) => word.charAt(0).toUpperCase() + word.slice(1))
        .join(" ");
  }
}

/** A text field of the context an action recorded for its job. */
function contextText(job: JobListItem, key: string): string | undefined {
  const context = job.action_context?.context as Record<string, unknown> | null | undefined;
  const value = context?.[key];
  return typeof value === "string" && value ? value : undefined;
}

/** "notes.txt" for ".../Docs/notes.txt" on any platform. */
function fileName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() || path;
}

/**
 * Extracts a meaningful display name from the job's action context
 */
export function getJobDisplayName(job: JobListItem): string {
  if (!job.action_context?.action_type) {
    return getJobFallbackName(job.name);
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
          return i18n.t("dialogs:jobs.copyingFile", { name: fileName(source) });
        }
        break;
      }
      case "files.move": {
        const source = extractSourcePath(action_input);
        if (source) {
          return i18n.t("dialogs:jobs.movingFile", { name: fileName(source) });
        }
        break;
      }
      case "files.rename": {
        const target = extractTargetPath(action_input);
        if (target) {
          return i18n.t("dialogs:jobs.renamingFile", { name: fileName(target) });
        }
        break;
      }
      case "files.delete": {
        const target = extractTargetPath(action_input);
        if (target) {
          return i18n.t("dialogs:jobs.deletingFile", { name: fileName(target) });
        }
        break;
      }
      case "media.thumbnail":
        return i18n.t("dialogs:jobs.generatingThumbnails");
      case "media.extract":
        return i18n.t("dialogs:jobs.extractingMedia");
      case "indexing.start":
      case "indexing.scan":
        return i18n.t("dialogs:jobs.indexingLocation");
      case "locations.rescan": {
        const name = contextText(job, "location_name");
        return name
          ? i18n.t("dialogs:jobs.scanningNamedVolume", { name })
          : i18n.t("dialogs:jobs.indexingLocation");
      }
      case "cloud_sync.run":
      case "cloud_sync.create": {
        const name = contextText(job, "pair_name");
        return name
          ? i18n.t("dialogs:jobs.syncingNamedPair", { name })
          : i18n.t("dialogs:jobs.cloudSync");
      }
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

  // An action context whose input has no readable path still names the job's kind.
  return getJobFallbackName(job.name);
}

/**
 * Gets the subtext to display below the job title
 */
export function indexingPhase(job: JobListItem): string | undefined {
 if (job.name !== "indexer") return;
 switch (job.current_phase ?? job.generic_progress?.phase) {
  case "Discovery": return i18n.t("dialogs:jobs.discoveringFiles");
  case "Processing": return i18n.t("dialogs:jobs.processingEntries");
  case "Content Identification": return i18n.t("dialogs:jobs.identifyingContent");
  case "Finalizing": return i18n.t("dialogs:jobs.finishingIndex");
 }
}

export function getJobSubtext(job: JobListItem): string {
  switch (job.status) {
    case "running": {
      const phase = indexingPhase(job);
      if (phase) return phase;
      const wingdrop = wingdropMessage(job);
      if (wingdrop) return wingdrop;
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
  if (isAwaitingAcceptance(job)) return i18n.t("dialogs:jobs.waiting");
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
/**
 * The readable path of a serialized `WingPath`: `{ Physical: { path } }` from the Explorer,
 * `{ Local: { path } }`, `{ Cloud: { path } }`, or a plain string. Content and sidecar paths
 * have none.
 */
function wingPathText(value: JsonValue | undefined): string | null {
  if (typeof value === "string") {
    return value;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return null;
  }
  for (const variant of ["Physical", "Local", "Cloud"]) {
    const inner = (value as Record<string, JsonValue>)[variant];
    if (typeof inner === "object" && inner !== null && !Array.isArray(inner)) {
      const path = (inner as Record<string, JsonValue>).path;
      if (typeof path === "string") {
        return path;
      }
    }
  }
  return null;
}

/** The first readable path of `input[single]`, or of `input[batch].paths`. */
function firstPath(input: JsonValue, single: string, batch: string): string | null {
  if (typeof input !== "object" || input === null || Array.isArray(input)) {
    return null;
  }
  const fields = input as Record<string, JsonValue>;
  if (single in fields) {
    return wingPathText(fields[single]);
  }
  const group = fields[batch];
  if (typeof group === "object" && group !== null && !Array.isArray(group)) {
    const paths = (group as Record<string, JsonValue>).paths;
    if (Array.isArray(paths) && paths.length > 0) {
      return wingPathText(paths[0]);
    }
  }
  return null;
}

function extractPath(input: JsonValue): string | null {
  return firstPath(input, "path", "paths");
}

function extractSourcePath(input: JsonValue): string | null {
  return firstPath(input, "source", "sources");
}

function extractTargetPath(input: JsonValue): string | null {
  return firstPath(input, "target", "targets");
}
