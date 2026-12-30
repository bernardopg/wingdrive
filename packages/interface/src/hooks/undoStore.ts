import { create } from "zustand";

/** The step is over, but not as asked. The store drops it, so that the next undo reaches the step before. */
export class UndoOverError extends Error {}

type UndoEntry = { id: string; libraryId: string; label: string; run: () => Promise<void> };

// ponytail: 20 session-only entries; persist a daemon journal if restart recovery is required.
export const useUndoStore = create<{
	entries: UndoEntry[];
	busy: boolean;
	record: (entry: Omit<UndoEntry, "id">) => void;
	undo: (libraryId: string) => Promise<string | null>;
}>((set, get) => ({
	entries: [],
	busy: false,
	record: (entry) => set((state) => ({entries: [...state.entries, {...entry, id: crypto.randomUUID()}].slice(-20)})),
	undo: async (libraryId) => {
		if (get().busy) return null;
		const entry = get().entries.slice().reverse().find((entry) => entry.libraryId === libraryId);
		if (!entry) return null;
		const drop = () => set((state) => ({entries: state.entries.filter((item) => item.id !== entry.id)}));
		set({busy: true});
		try {
			await entry.run().catch((error: unknown) => {
				if (error instanceof UndoOverError) drop();
				throw error;
			});
			drop();
			return entry.label;
		} finally { set({busy: false}); }
	},
}));
