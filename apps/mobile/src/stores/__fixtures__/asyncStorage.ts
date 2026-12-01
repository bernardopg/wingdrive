export const storage = new Map<string, string>();
let storageAvailable = true;

export function setStorageAvailable(available: boolean) {
	storageAvailable = available;
}

function requireStorage() {
	if (!storageAvailable) throw new Error("Storage unavailable");
}

export const asyncStorage = {
	clear: async () => {
		requireStorage();
		storage.clear();
	},
	getItem: async (key: string) => {
		requireStorage();
		return storage.get(key) ?? null;
	},
	setItem: async (key: string, value: string) => {
		requireStorage();
		storage.set(key, value);
	},
	removeItem: async (key: string) => {
		requireStorage();
		storage.delete(key);
	},
};
