/**
 * Splits a device path into its root and folder names.
 *
 * Windows paths (`C:\Users\wing`) use the drive as their root and a backslash between folders;
 * other paths start at `/`. Splitting a Windows path on `/` alone left it as one name, so the
 * path bar showed the whole path as the folder name.
 */
export function splitPhysicalPath(path: string): {root: string; parts: string[]; separator: string} {
	const drive = /^([A-Za-z]:)(?:[\\/]|$)/.exec(path);
	if (drive) {
		return {
			root: `${drive[1]}\\`,
			parts: path.slice(drive[0].length).split(/[\\/]/).filter(Boolean),
			separator: '\\'
		};
	}
	return {root: '/', parts: path.split('/').filter(Boolean), separator: '/'};
}

/** Name of the folder a device path points at, or its root when it has no folders. */
export function physicalFolderName(path: string): string {
	const {root, parts} = splitPhysicalPath(path);
	return parts[parts.length - 1] ?? root;
}

/** The root and each folder of a device path, with the path that leads to it. */
export function physicalPathSegments(path: string): {name: string; path: string}[] {
	const {root, parts, separator} = splitPhysicalPath(path);
	return [
		{name: root, path: root},
		...parts.map((part, index) => ({
			name: part,
			path: root + parts.slice(0, index + 1).join(separator)
		}))
	];
}
