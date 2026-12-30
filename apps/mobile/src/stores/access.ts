import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";
import AsyncStorage from "@react-native-async-storage/async-storage";

interface AccessStore {
	/** The person heard which devices lost their access through the update. Kept, so it is said once per phone. */
	told: boolean;
	/**
	 * Devices without an answer whose question the person closed, or that were there before the update.
	 * They are not asked about again by themselves. Kept.
	 */
	quiet: string[];
	/** Devices that were paired just now in this app. They are asked about in any case. */
	asked: string[];
	/** Questions of other devices that the person put aside until the next start */
	later: string[];
	/** Asks about these devices, one after the other */
	ask: (deviceIds: readonly string[]) => void;
	/** The question about a device was closed without an answer */
	close: (deviceId: string) => void;
	putOff: (requestId: string) => void;
	/** Brings questions back that were put aside */
	review: (requestIds: readonly string[]) => void;
	/** The update was explained. `quiet` are the devices that have no answer now. */
	tell: (quiet: readonly string[]) => void;
	/** Forgets devices that have an answer or are gone, so that a new pairing with one is asked about */
	keepQuiet: (deviceIds: readonly string[]) => void;
}

const without = (ids: readonly string[], gone: readonly string[]) => ids.filter((id) => !gone.includes(id));

/**
 * What only this phone knows about the questions of access. Who may see what always comes from the
 * core (`access.*`), so nothing here gives or takes access.
 */
export const useAccessStore = create<AccessStore>()(
	persist(
		(set, get) => ({
			told: false,
			quiet: [],
			asked: [],
			later: [],
			ask: (ids) =>
				set((state) => ({ quiet: without(state.quiet, ids), asked: [...without(state.asked, ids), ...ids] })),
			close: (id) => set((state) => ({ asked: without(state.asked, [id]), quiet: [...without(state.quiet, [id]), id] })),
			putOff: (id) => set((state) => ({ later: [...without(state.later, [id]), id] })),
			review: (ids) => set((state) => ({ later: without(state.later, ids) })),
			tell: (ids) => set((state) => ({ told: true, quiet: [...without(state.quiet, ids), ...ids] })),
			keepQuiet: (ids) => {
				const quiet = get().quiet.filter((id) => ids.includes(id));
				if (quiet.length < get().quiet.length) set({ quiet });
			},
		}),
		{
			name: "wingdrive-access",
			storage: createJSONStorage(() => AsyncStorage),
			partialize: ({ told, quiet }) => ({ told, quiet }),
		},
	),
);
