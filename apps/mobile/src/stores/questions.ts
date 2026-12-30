import { useEffect } from "react";
import { create } from "zustand";

/** Who asks. A question of an earlier entry goes first: an offer of files ends on its own after a few minutes. */
const ASKERS = ["wingdrop", "access"] as const;
export type Asker = (typeof ASKERS)[number];

type Waiting = Partial<Record<Asker, readonly string[]>>;

interface QuestionStore {
	waiting: Waiting;
	/** The one question on screen, or null */
	current: string | null;
	/** Replaces everything that one asker wants to ask */
	offer: (asker: Asker, questions: readonly string[]) => void;
}

/** The question on screen stays until it is answered or closed. Then the next one has its turn. */
export function nextTurn(waiting: Waiting, current: string | null): string | null {
	const all = ASKERS.flatMap((asker) => waiting[asker] ?? []);
	return current !== null && all.includes(current) ? current : (all[0] ?? null);
}

/** The questions that the app asks by itself, on any screen. One at a time, so that none covers another one. */
export const useQuestionStore = create<QuestionStore>((set) => ({
	waiting: {},
	current: null,
	offer: (asker, questions) =>
		set((state) => {
			const waiting = { ...state.waiting, [asker]: questions };
			return { waiting, current: nextTurn(waiting, state.current) };
		}),
}));

/**
 * Puts the questions of one asker in the queue, the most urgent one first, and returns the one that
 * may be shown now. Each id must be unique in the whole app. An asker that leaves takes its
 * questions with it.
 */
export function useQuestionTurn(asker: Asker, questions: readonly string[]): string | null {
	const key = JSON.stringify(questions);
	useEffect(() => useQuestionStore.getState().offer(asker, JSON.parse(key)), [asker, key]);
	useEffect(() => () => useQuestionStore.getState().offer(asker, []), [asker]);
	return useQuestionStore(({ current }) => (current !== null && questions.includes(current) ? current : null));
}

/** How many questions come after the one on screen. */
export function useQuestionsBehind(): number {
	return useQuestionStore(({ waiting, current }) =>
		Math.max(0, ASKERS.flatMap((asker) => waiting[asker] ?? []).length - (current === null ? 0 : 1)),
	);
}
