/**
 * The absolute path a typed location means. A leading `~` is the home folder
 * when it is known (`~` alone, or `~/...`); any other path without a leading
 * slash is relative to the folder being shown, as in Dolphin and a shell.
 * `.` and `..` segments are resolved. Returns null for blank input or an
 * unresolved `~`.
 *
 * Windows paths keep their form: a drive path (`C:\Users`, `C:/Users`) or a
 * network path (`\\server\share`) is absolute, a name typed in a Windows
 * folder joins it with a backslash, and a path that starts with one slash
 * means the root of the drive being shown. Before this, `C:\Users\wing` typed
 * in `C:\Users` became `/C:\Users/C:\Users\wing`, which Windows rejects.
 */
export function resolveTypedPath(
	input: string,
	home: string | null,
	current: string
): string | null {
	const typed = input.trim();
	if (!typed) return null;
	let joined: string;
	if (typed === '~' || typed.startsWith('~/') || typed.startsWith('~\\')) {
		if (!home) return null;
		joined = `${home}/${typed.slice(1)}`;
	} else if (DRIVE.test(typed) || UNC.test(typed)) {
		joined = typed;
	} else if (typed.startsWith('/') || typed.startsWith('\\')) {
		const drive = DRIVE.exec(current);
		joined = drive ? `${drive[1]}${typed}` : typed;
	} else {
		joined = `${current}/${typed}`;
	}
	return normalizePath(joined);
}

/** A drive path: `C:`, `C:\...` or `C:/...`. */
const DRIVE = /^([A-Za-z]:)(?:[\\/]|$)/;
/** A network path: `\\server\share\...`. */
const UNC = /^\\\\[^\\/]+[\\/][^\\/]+/;

function normalizePath(path: string): string {
	const drive = DRIVE.exec(path);
	if (drive) {
		return `${drive[1].toUpperCase()}\\${resolveSegments(path.slice(drive[0].length).split(/[\\/]/)).join('\\')}`;
	}
	if (UNC.test(path)) {
		const [server, share, ...rest] = path.slice(2).split(/[\\/]/);
		const parts = resolveSegments(rest);
		return `\\\\${[server, share, ...parts].join('\\')}`;
	}
	return `/${resolveSegments(path.split('/')).join('/')}`;
}

/** Drops empty and `.` segments and lets each `..` remove the one before it. */
function resolveSegments(segments: string[]): string[] {
	const resolved: string[] = [];
	for (const segment of segments) {
		if (!segment || segment === '.') continue;
		if (segment === '..') resolved.pop();
		else resolved.push(segment);
	}
	return resolved;
}
