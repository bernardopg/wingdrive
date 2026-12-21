import {toast} from '@wingdrive/primitives';
import type {WingPath} from '@wingdrive/ts-client';
import {useEffect, useRef} from 'react';
import {useFileOperationDialog} from '../../../components/modals/FileOperationModal';
import {usePaneFocusedRef} from '../../../components/TabManager/PaneContext';
import {usePlatform} from '../../../contexts/PlatformContext';
import {useWingDriveClient} from '../../../contexts/WingDriveContext';
import {i18n} from '../../../i18n';
import {
	resolveExternalDrop,
	type ExternalDropRejectionReason
} from './resolveExternalDrop';
import {canCommit, findDrop, finishDrop} from './windowDrop';

const REJECTION_MESSAGES: Record<ExternalDropRejectionReason, string> = {
	'no-files': 'externalDrop.noFiles',
	'no-destination': 'externalDrop.noDestination',
	'not-physical': 'externalDrop.notPhysical'
};

/**
 * Imports files dragged from the operating system into the current Explorer folder.
 *
 * A drop without a physical destination is rejected with an explicit toast
 * instead of being silently swallowed. Valid drops open the file operation
 * dialog so conflicts are resolved before the copy job starts; job progress
 * and per-file failures are then reported through the Job Manager.
 */
export function useExternalFileDrop(
	destination: WingPath | null,
	localSlug?: string
) {
	const focused = usePaneFocusedRef();
	const client = useWingDriveClient();
	const slug = useRef(localSlug);
	slug.current = localSlug;
	const platform = usePlatform();
	const openFileOperation = useFileOperationDialog();

	const destinationRef = useRef(destination);
	const openFileOperationRef = useRef(openFileOperation);

	useEffect(() => {
		destinationRef.current = destination;
	}, [destination]);

	useEffect(() => {
		openFileOperationRef.current = openFileOperation;
	}, [openFileOperation]);

	useEffect(() => {
		const subscribe = platform.onExternalFileDrop;
		if (!subscribe) return;

		let cancelled = false;
		let unlisten: (() => void) | undefined;
		// `over` events carry no paths, so remember the ones from `enter`
		let hoveredPaths: string[] = [];

		const handleDrop = async (paths: string[]) => {
			if (cancelled || !focused.current) return;
			const library = client.getCurrentLibraryId();
			const decision = resolveExternalDrop(destinationRef.current, paths);
			if (decision.kind === 'reject') {
				toast.warning({
					title: i18n.t('explorer:externalDrop.title'),
					body: i18n.t(
						`explorer:${REJECTION_MESSAGES[decision.reason]}`
					)
				});
				return;
			}
			const target = decision.destination;
			const folder =
				'Physical' in target &&
				['local', slug.current].includes(target.Physical.device_slug)
					? target.Physical.path
					: null;
			const offer = platform.getCurrentWindowLabel
				? await findDrop(paths)
				: null;
			const allowed = async () => {
				if (
					cancelled ||
					!focused.current ||
					!library ||
					library !== client.getCurrentLibraryId() ||
					JSON.stringify(destinationRef.current) !==
						JSON.stringify(target)
				)
					return false;
				if (offer && (!folder || offer.library !== library))
					return false;
				if (
					folder &&
					platform.dropTargetWritable &&
					!(await platform.dropTargetWritable(folder))
				)
					return false;
				if (offer && !(await canCommit(offer, library))) return false;
				return (
					!cancelled &&
					focused.current &&
					library === client.getCurrentLibraryId() &&
					JSON.stringify(destinationRef.current) ===
						JSON.stringify(target)
				);
			};
			const denied = () => i18n.t('explorer:externalDrop.unavailable');
			if (!(await allowed())) {
				if (!cancelled) toast.error(denied());
				return;
			}
			void openFileOperationRef.current({
				operation: offer?.operation ?? 'copy',
				validateDrop: async () => {
					if (!(await allowed())) throw new Error(denied());
				},
				onSettled: offer ? () => finishDrop(offer.id) : undefined,
				sources: decision.sources,
				destination: decision.destination
			});
		};

		subscribe
			.call(platform, (event) => {
				switch (event.type) {
					case 'enter':
						hoveredPaths = event.paths;
						break;
					case 'leave':
						hoveredPaths = [];
						break;
					case 'drop': {
						const paths = event.paths.length
							? event.paths
							: hoveredPaths;
						hoveredPaths = [];
						void handleDrop(paths).catch(() =>
							toast.error(
								i18n.t('explorer:externalDrop.unavailable')
							)
						);
						break;
					}
				}
			})
			.then((fn) => {
				if (cancelled) fn();
				else unlisten = fn;
			})
			.catch((error) => {
				if (cancelled) return;
				console.error(
					'Failed to subscribe to external file drops',
					error
				);
			});

		return () => {
			cancelled = true;
			unlisten?.();
		};
		// Subscribe once per window; the destination is read through a ref so
		// navigation does not resubscribe mid-drag.
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, []);
}
