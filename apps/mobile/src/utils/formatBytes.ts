const UNITS = ["B", "KB", "MB", "GB", "TB", "PB"];

export function byteValue(bytes: number): { value: string; unit: string } {
	if (bytes === 0) return { value: "0", unit: "B" };
	const index = Math.floor(Math.log(bytes) / Math.log(1024));
	return {
		value: (bytes / Math.pow(1024, index)).toFixed(1),
		unit: UNITS[index],
	};
}

export function formatBytes(bytes: number): string {
	const { value, unit } = byteValue(bytes);
	return `${value} ${unit}`;
}
