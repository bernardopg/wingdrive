import { useCallback, useLayoutEffect, useRef } from "react";
import { useTopBar, useTopBarInternal, TopBarItem, TopBarPosition } from "./Context";

const GAP = 8;
const OVERFLOW_BUTTON_WIDTH = 44;
/** px-3 on each side of the bar. */
const SIDE_PADDING = 12;
/** gap-3 between the three sections. */
const SECTION_GAPS = 24;

function sortByPriority(a: TopBarItem, b: TopBarItem): number {
	const priorityOrder = { high: 0, normal: 1, low: 2 };
	return priorityOrder[a.priority] - priorityOrder[b.priority];
}

/**
 * Splits `items` into the ones that fit in `containerWidth` and the ones that go to the overflow
 * menu. High-priority items always stay. `usedWidth` includes the overflow button when one shows.
 */
export function calculateFitting(
	items: TopBarItem[],
	containerWidth: number
): { visible: TopBarItem[]; overflow: TopBarItem[]; usedWidth: number } {
	const visible: TopBarItem[] = [];
	const overflow: TopBarItem[] = [];

	let usedWidth = 0;
	let willHaveOverflow = false;
	const SAFETY_MARGIN = 60; // Extra buffer to prevent items from going off-screen

	// First pass: add all high-priority items
	for (const item of items) {
		if (item.priority === "high") {
			visible.push(item);
			usedWidth += item.width + GAP;
		}
	}

	// Second pass: add normal/low priority items until we run out of space
	for (const item of items) {
		if (item.priority === "high") continue;

		const itemWidth = item.width + GAP;
		const reservedSpace = overflow.length > 0 || willHaveOverflow ? OVERFLOW_BUTTON_WIDTH : 0;

		if (usedWidth + itemWidth + reservedSpace + SAFETY_MARGIN <= containerWidth) {
			visible.push(item);
			usedWidth += itemWidth;
		} else {
			overflow.push(item);
			willHaveOverflow = true;
		}
	}

	if (overflow.length > 0) usedWidth += OVERFLOW_BUTTON_WIDTH;
	return { visible, overflow, usedWidth };
}

/**
 * Fits both sides of the bar into `totalAvailable`.
 *
 * The left side gets up to 45%. The right side gets what the left side and the center leave, not
 * a fixed 45% of its own: the left side keeps its high-priority items whatever their width, and
 * with a file selected and the Inspector open it went past its share, so the last right button
 * was cut at the edge of the bar.
 */
export function fitSides(
	leftItems: TopBarItem[],
	rightItems: TopBarItem[],
	centerItems: TopBarItem[],
	totalAvailable: number
) {
	const centerWidth = centerItems.reduce((sum, item) => sum + item.width + GAP, 0);
	const left = calculateFitting(leftItems, totalAvailable * 0.45);
	const right = calculateFitting(
		rightItems,
		Math.max(0, totalAvailable - left.usedWidth - centerWidth)
	);
	return { left, right };
}

/** Room for items in a bar of `barWidth` pixels whose left padding is `leftPadding`, or the usual one for 0. */
export function availableWidth(barWidth: number, leftPadding = 0): number {
	return Math.max(0, barWidth - (leftPadding || SIDE_PADDING) - SIDE_PADDING - SECTION_GAPS);
}

export function useOverflowCalculation(leftPadding = 0) {
	const { items, leftContainerRef, rightContainerRef } = useTopBar();
	const { setVisibleItems, setOverflowItems, recalculationTrigger } = useTopBarInternal();
	const parentContainerRef = useRef<HTMLDivElement>(null);
	const parentWidthRef = useRef(0);

	const lastVisibleRef = useRef<Set<string>>(new Set());
	const lastOverflowRef = useRef<Map<TopBarPosition, TopBarItem[]>>(new Map());

	const calculateOverflow = useCallback(() => {
		if (!leftContainerRef?.current || !rightContainerRef?.current || !parentContainerRef.current) return;

		const parentWidth = parentWidthRef.current;
		if (!parentWidth) return;

		// Calculate how much space each side can use
		// We split available width: left takes what it needs, right takes what it needs,
		// center (flex-1) takes the rest
		const totalAvailable = availableWidth(parentWidth, leftPadding);

		const leftItems = Array.from(items.values())
			.filter(item => item.position === "left")
			.sort(sortByPriority);

		const rightItems = Array.from(items.values())
			.filter(item => item.position === "right")
			.sort(sortByPriority);

		const centerItems = Array.from(items.values())
			.filter(item => item.position === "center");

		const { left: leftResult, right: rightResult } = fitSides(
			leftItems,
			rightItems,
			centerItems,
			totalAvailable,
		);

		const newVisibleItems = new Set([
			...leftResult.visible.map(item => item.id),
			...rightResult.visible.map(item => item.id),
			...centerItems.map(item => item.id),
		]);

		const newOverflowItems = new Map<TopBarPosition, TopBarItem[]>([
			["left", leftResult.overflow],
			["right", rightResult.overflow],
			["center", []],
		]);

		// Only update if visible items actually changed
		const visibleChanged =
			newVisibleItems.size !== lastVisibleRef.current.size ||
			!Array.from(newVisibleItems).every(id => lastVisibleRef.current.has(id));

		// Only update if overflow items actually changed
		const overflowChanged =
			leftResult.overflow.length !== (lastOverflowRef.current.get("left")?.length ?? 0) ||
			rightResult.overflow.length !== (lastOverflowRef.current.get("right")?.length ?? 0);

		if (visibleChanged) {
			lastVisibleRef.current = newVisibleItems;
			setVisibleItems(newVisibleItems);
		}

		if (overflowChanged) {
			lastOverflowRef.current = newOverflowItems;
			setOverflowItems(newOverflowItems);
		}
	}, [items, leftContainerRef, rightContainerRef, setVisibleItems, setOverflowItems, leftPadding]);

	useLayoutEffect(() => {
		calculateOverflow();
	}, [calculateOverflow, recalculationTrigger]);

	// Watch parent container size changes with ResizeObserver
	useLayoutEffect(() => {
		const parentEl = parentContainerRef.current;
		if (!parentEl) return;

		const resizeObserver = new ResizeObserver(([entry]) => {
			parentWidthRef.current = entry.borderBoxSize[0]?.inlineSize ?? entry.contentRect.width;
			calculateOverflow();
		});

		resizeObserver.observe(parentEl);

		return () => {
			resizeObserver.disconnect();
		};
	}, [calculateOverflow]);

	return parentContainerRef;
}
