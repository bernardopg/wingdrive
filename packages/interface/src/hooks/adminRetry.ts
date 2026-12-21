import {toast} from '@wingdrive/primitives';
import {useCallback, useRef} from 'react';

import {usePlatform, type AdminOperation} from '../contexts/PlatformContext';
import {useTranslation} from '../i18n';
import {useRefetchFileListings} from './useRefetchFileListings';

/** Whether an error message says the user lacks the rights for the change. */
export function isPermissionError(message: string): boolean {
	return (
		/permission denied|operation not permitted|os error (1|13)\b|EACCES|EPERM/i.test(message) ||
		isWindowsAccessDenied(message)
	);
}

/**
 * `ERROR_ACCESS_DENIED` (5) and `ERROR_PRIVILEGE_NOT_HELD` (1314) as Rust reports
 * them on Windows: "Access is denied. (os error 5)", with the text in the language
 * of Windows. Elsewhere `os error 5` is an input/output error, not a permission one.
 */
function isWindowsAccessDenied(message: string): boolean {
	return /os error (5|1314)\b/i.test(message) && !/input\/output error/i.test(message);
}

/**
 * Reports a failed file operation, offering to repeat it as administrator
 * when the failure was a permission error and the platform supports it.
 */
export function useAdminRetry() {
	const {t} = useTranslation('common');
	const platform = usePlatform();
	const refetchListings = useRefetchFileListings();

	// Repeated clicks while the OS prompt is open must not start another helper.
	const pending = useRef(false);
	const runAsAdmin = useCallback(
		async (operation: AdminOperation, onCancelled?: () => void) => {
			if (!platform.runAsAdmin || pending.current) return false;
			pending.current = true;
			try {
				const outcome = await platform.runAsAdmin(operation);
				if (outcome.status === 'cancelled') {
					if (onCancelled) onCancelled();
					else toast.info(t('admin.cancelled'));
					return false;
				}
				refetchListings();
				if (outcome.status === 'partial') {
					const error = outcome.failures
						.map((failure) => `${failure.path}: ${failure.error}`)
						.join('; ');
					toast.error(t('admin.partial', {error}));
					return true;
				}
				toast.success(t('admin.done'));
				return true;
			} catch (error) {
				toast.error(t('admin.failed', {error: String(error)}));
				return false;
			} finally {
				pending.current = false;
			}
		},
		[platform, refetchListings, t]
	);

	/** Whether `message` can be answered with an administrator retry. */
	const canRetry = useCallback(
		(message: string) => !!platform.runAsAdmin && isPermissionError(message),
		[platform]
	);

	const report = useCallback(
		(message: string, operation: AdminOperation | null, detail: string = message) => {
			if (operation && canRetry(detail)) {
				toast.error(message, {
					action: {label: t('admin.retry'), onClick: () => void runAsAdmin(operation)}
				});
			} else {
				toast.error(message);
			}
		},
		[canRetry, runAsAdmin, t]
	);

	return {report, canRetry, runAsAdmin};
}
