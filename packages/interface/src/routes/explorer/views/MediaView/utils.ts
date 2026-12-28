import type { File } from "@wingdrive/ts-client";
import { uiLocale } from "../../../../i18n";

/** A day, or the first and the last of several days, in the language of the interface. */
export function formatDays(one: Date, other: Date): string {
	const days = new Intl.DateTimeFormat(uiLocale(), {
		year: "numeric",
		month: "long",
		day: "numeric",
	});
	// The view can be sorted either way, and a range reads from the older day.
	return one <= other ? days.formatRange(one, other) : days.formatRange(other, one);
}

export function getItemDate(file: File): string | null {
	// Use modified_at (date modified). Later this will support sort options like date_taken
	return file.modified_at || null;
}

export function normalizeDateToMidnight(dateString: string): Date {
	const date = new Date(dateString);
	date.setHours(0, 0, 0, 0);
	return date;
}
