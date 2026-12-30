import { beforeEach, describe, expect, test } from "bun:test";
import { nextTurn, useQuestionStore } from "./questions";

const { offer } = useQuestionStore.getState();
const current = () => useQuestionStore.getState().current;

beforeEach(() => useQuestionStore.setState({ waiting: {}, current: null }));

describe("the queue of questions", () => {
	test("an offer of files that comes later waits behind the question on screen", () => {
		offer("access", ["device:desk"]);
		offer("wingdrop", ["drop"]);
		expect(current()).toBe("device:desk");
		offer("access", []);
		expect(current()).toBe("drop");
	});

	test("no question covers an offer that is being answered", () => {
		offer("wingdrop", ["drop"]);
		offer("access", ["lost", "request:1"]);
		expect(current()).toBe("drop");
		offer("wingdrop", []);
		expect(current()).toBe("lost");
	});

	test("two questions of one asker come one after the other, also when the list changes its order", () => {
		offer("access", ["request:1", "request:2"]);
		offer("access", ["request:2", "request:1"]);
		expect(current()).toBe("request:1");
		offer("access", ["request:2"]);
		expect(current()).toBe("request:2");
		offer("access", []);
		expect(current()).toBeNull();
	});

	test("an offer of files goes first when both wait, because it ends after a few minutes", () => {
		expect(nextTurn({ access: ["lost"], wingdrop: ["drop"] }, null)).toBe("drop");
		expect(nextTurn({ access: ["lost"], wingdrop: ["drop"] }, "gone")).toBe("drop");
	});
});
