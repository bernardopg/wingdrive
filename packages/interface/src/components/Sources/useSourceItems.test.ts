import type { SourceItem } from "@wingdrive/ts-client";
import { describe, expect, test } from "bun:test";

const { hasNewer, SOURCE_PAGE_SIZE, withFirstPage } = await import("./useSourceItems");

/** Items at the positions from `newest` down to `oldest`. */
function items(newest: number, oldest: number, title = "old"): SourceItem[] {
	return Array.from({ length: newest - oldest + 1 }, (_, index) => {
		const position = newest - index;
		return {
			id: `item-${position}`, position, external_id: `${position}`, title, preview: null,
			subtitle: null, date: null, quarantined: false,
		};
	});
}
const positions = (list: SourceItem[]) => list.map((item) => item.position);

describe("a first page that was read again", () => {
	test("keeps what was loaded below it when the two meet", () => {
		const list = withFirstPage(items(300, 51), items(330, 231, "new"));
		expect(positions(list)).toEqual(positions(items(330, 51)));
		expect(list.filter((item) => item.title === "new")).toHaveLength(SOURCE_PAGE_SIZE);
	});

	test("starts the list over when more than a page arrived", () => {
		expect(positions(withFirstPage(items(300, 51), items(1300, 1201)))).toEqual(positions(items(1300, 1201)));
	});

	test("is the whole list when it is not full", () => {
		expect(positions(withFirstPage(items(300, 51), items(40, 1)))).toEqual(positions(items(40, 1)));
		expect(withFirstPage(items(300, 51), [])).toEqual([]);
	});

	test("has newer items only when one stands above the list", () => {
		expect(hasNewer(items(300, 201), items(301, 202))).toBe(true);
		expect(hasNewer(items(300, 201), items(300, 201, "changed"))).toBe(false);
		expect(hasNewer(items(300, 201), items(299, 200))).toBe(false);
		expect(hasNewer([], items(300, 201))).toBe(false);
	});
});
