import {
	getContentKind,
	type DerivativeFormats,
	type File,
	type SidecarKind
} from '@wingdrive/ts-client';
import {useCallback} from 'react';
import {useCoreQuery} from '../contexts/WingDriveContext';

type Described = Pick<File, 'extension' | 'size' | 'content_kind' | 'content_identity'>;

/**
 * Whether the daemon can make `kind` of a file, by the rule of `DerivativeFormats::cover` in the
 * core. False for every kind that is not in the table, which an older daemon leaves empty.
 */
export function canMake(
	formats: readonly DerivativeFormats[],
	kind: SidecarKind,
	file: Described
): boolean {
	const table = formats.find((entry) => entry.kind === kind);
	if (!table) return false;
	if (table.max_bytes != null && file.size > table.max_bytes) return false;
	const extension = file.extension?.toLowerCase();
	return (
		table.content_kinds.includes(getContentKind(file)) ||
		(!!extension && table.extensions.includes(extension))
	);
}

/**
 * What can be made of which file. The daemon decides it, so a build without speech recognition
 * offers no transcripts, and one without HEIF support no thumbnails of HEIC pictures.
 */
export function useDerivatives() {
	const {data} = useCoreQuery(
		{type: 'media.formats', input: {}},
		// It is a part of the build.
		{staleTime: Infinity}
	);
	const formats = data?.derivatives;
	return {
		/** Whether the daemon can make `kind` of this file. */
		canMake: useCallback(
			(kind: SidecarKind, file: Described) => canMake(formats ?? [], kind, file),
			[formats]
		),
		/** Whether the daemon can make `kind` of any file. */
		makes: useCallback(
			(kind: SidecarKind) => !!formats?.some((entry) => entry.kind === kind),
			[formats]
		)
	};
}
