import type { StateStorage } from "zustand/middleware";
import AsyncStorage from "@react-native-async-storage/async-storage";

/** Keeps a store on the phone. */
export const asyncStorageAdapter: StateStorage = {
	getItem: (name) => AsyncStorage.getItem(name),
	setItem: (name, value) => AsyncStorage.setItem(name, value),
	removeItem: (name) => AsyncStorage.removeItem(name),
};
