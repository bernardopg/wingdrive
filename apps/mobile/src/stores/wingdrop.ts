import { create } from "zustand";
import type { Notice, SendResult, SentDrop } from "../components/wingdrop/wingdropLogic";

interface WingdropStore {
	/** Offers the user put aside; they stay in the transfers list until they expire */
	snoozed: string[];
	/** Sends started in this session, by job id */
	sent: Record<string, SentDrop>;
	/** How sends ended, by job id. An event can arrive before the send action returns its job. */
	results: Record<string, SendResult>;
	/** Failures the user has seen, by job id */
	dismissed: string[];
	notices: Notice[];
	snooze: (dropId: string) => void;
	review: (dropId: string) => void;
	trackSend: (jobId: string, drop: SentDrop) => void;
	endSend: (jobId: string, result: SendResult) => void;
	/** Forgets the stage of a send once its files are removed */
	clearStage: (jobId: string) => void;
	dismissFailure: (jobId: string) => void;
	notify: (notices: Notice[]) => void;
	dismissNotice: (id: string) => void;
	reset: () => void;
}

const EMPTY = { snoozed: [], sent: {}, results: {}, dismissed: [], notices: [] };

/**
 * What only this session knows about Wingdrop. The drops themselves come from the core
 * (`network.wingdrop.incoming` and the job list), so nothing here can contradict them.
 */
export const useWingdropStore = create<WingdropStore>((set) => ({
	...EMPTY,
	snooze: (dropId) => set((state) => ({ snoozed: [...state.snoozed, dropId] })),
	review: (dropId) => set((state) => ({ snoozed: state.snoozed.filter((id) => id !== dropId) })),
	trackSend: (jobId, drop) => set((state) => ({ sent: { ...state.sent, [jobId]: drop } })),
	// The first result stays: the core's typed one comes before the end of the job.
	endSend: (jobId, result) =>
		set((state) => (state.results[jobId] ? {} : { results: { ...state.results, [jobId]: result } })),
	clearStage: (jobId) =>
		set((state) => {
			const drop = state.sent[jobId];
			return drop ? { sent: { ...state.sent, [jobId]: { ...drop, stage: undefined } } } : {};
		}),
	dismissFailure: (jobId) => set((state) => ({ dismissed: [...state.dismissed, jobId] })),
	notify: (notices) =>
		set((state) => {
			const known = new Set(state.notices.map((notice) => notice.id));
			const added = notices.filter((notice) => !known.has(notice.id));
			return added.length ? { notices: [...state.notices, ...added] } : {};
		}),
	dismissNotice: (id) => set((state) => ({ notices: state.notices.filter((notice) => notice.id !== id) })),
	reset: () => set(EMPTY),
}));
