import {Info, Warning} from '@phosphor-icons/react';
import {GIVEN_ROLES, unchangedText, type AccessProblem, type GivenRole, type UnchangedLibrary} from '@wingdrive/ts-client';
import clsx from 'clsx';
import type {TFunction} from 'i18next';
import type {ReactNode} from 'react';

import {uiLocale, useTranslation} from '../../i18n';

/**
 * Form class of a dialog about access. The title and the buttons stay in view in a window of
 * 620 x 480, and the part between them scrolls.
 */
export const DIALOG_CLASS =
	'!my-4 !w-[min(520px,94vw)] !min-w-0 !max-w-none [&>fieldset]:flex [&>fieldset]:max-h-[calc(100dvh-2rem)] [&>fieldset]:flex-col';

const selectClass =
	'max-w-full shrink-0 rounded-md border border-app-line bg-app-input py-1 pl-2 pr-8 text-sm text-ink focus:outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:cursor-not-allowed disabled:opacity-60';

/**
 * Picks "Can view" or "Can edit"; with `allowNone` also "No access". Where every paired device has
 * a role, that last one is called "Like every paired device", because it takes nothing away.
 */
export function RoleSelect(props: {
	label: string;
	disabled?: boolean;
	value: GivenRole | null;
	allowNone: true;
	everyPaired?: boolean;
	onChange(role: GivenRole | null): void;
}): ReactNode;
export function RoleSelect(props: {
	label: string;
	disabled?: boolean;
	value: GivenRole;
	allowNone?: false;
	onChange(role: GivenRole): void;
}): ReactNode;
export function RoleSelect({
	label,
	value,
	onChange,
	allowNone,
	everyPaired,
	disabled
}: {
	label: string;
	value: GivenRole | null;
	onChange(role: GivenRole | null): void;
	allowNone?: boolean;
	everyPaired?: boolean;
	disabled?: boolean;
}) {
	const {t} = useTranslation('dialogs');
	return (
		<select
			aria-label={label}
			className={selectClass}
			value={value ?? ''}
			disabled={disabled}
			onChange={(event) => onChange(GIVEN_ROLES.find((role) => role === event.target.value) ?? null)}
		>
			{allowNone && <option value="">{t(everyPaired ? 'access.roles.likeEveryPaired' : 'access.roles.none')}</option>}
			{GIVEN_ROLES.map((role) => (
				<option key={role} value={role}>
					{t(`access.roles.${role}`)}
				</option>
			))}
		</select>
	);
}

/** A short text with a symbol. `warning` is for something that the person can regret. */
export function Note({
	tone = 'info',
	role,
	children
}: {
	tone?: 'info' | 'warning';
	role?: 'status' | 'alert' | 'note';
	children: ReactNode;
}) {
	const Icon = tone === 'warning' ? Warning : Info;
	return (
		<div
			role={role}
			className={clsx(
				'text-ink flex items-start gap-2 rounded-lg border px-3 py-2 text-xs leading-relaxed',
				tone === 'warning' ? 'border-status-warning/30 bg-status-warning/10' : 'border-app-line bg-app-input/60'
			)}
		>
			<Icon
				className={clsx('mt-0.5 size-4 shrink-0', tone === 'warning' ? 'text-status-warning' : 'text-symbol')}
				weight="fill"
				aria-hidden="true"
			/>
			<div className="min-w-0 space-y-1 [overflow-wrap:anywhere]">{children}</div>
		</div>
	);
}

/** The number that both screens show, in groups that are easy to read out. */
export function CompareCode({code, label}: {code: string; label: string}) {
	return (
		<output
			aria-label={`${label}: ${code}`}
			className="border-app-line bg-app-input text-ink block select-text rounded-lg border px-3 py-2 text-center font-mono text-xl font-semibold tracking-wider"
		>
			{code}
		</output>
	);
}

export function problemText(problem: AccessProblem, t: TFunction<'dialogs'>): string {
	switch (problem.kind) {
		case 'not_manager':
			return problem.name
				? t('access.problems.not_manager', {name: problem.name})
				: t('access.problems.not_manager_unnamed');
		case 'other':
			return t('access.problems.other', {error: problem.text});
		default:
			return t(`access.problems.${problem.kind}`);
	}
}

/** The libraries in which a choice does not count, each with its reason. */
export function UnchangedLibraries({libraries}: {libraries: readonly UnchangedLibrary[]}) {
	const {t} = useTranslation('dialogs');
	if (libraries.length === 0) return null;
	const reason = ({library_name: library, cause}: UnchangedLibrary) => {
		const text = unchangedText(cause);
		switch (text.key) {
			case 'notManager':
				return text.name
					? t('access.unchanged.notManager', {library, name: text.name})
					: t('access.unchanged.notManagerUnnamed', {library});
			case 'everyPairedDevice':
				return t('access.unchanged.everyPairedDevice', {library, role: t(`access.roles.${text.role}`)});
			default:
				return t(`access.unchanged.${text.key}`, {library});
		}
	};
	return (
		<Note tone="warning">
			<p className="font-medium">{t('access.unchanged.title')}</p>
			<ul className="list-disc space-y-1 pl-4">
				{libraries.map((library) => (
					<li key={library.library_id}>{reason(library)}</li>
				))}
			</ul>
		</Note>
	);
}

/** Loading, an older version, or a failed request with a way to repeat it. */
export function NotLoaded({problem, retry}: {problem: AccessProblem | null; retry(): void}) {
	const {t} = useTranslation('dialogs');
	if (!problem) {
		return (
			<p role="status" className="text-ink-dull text-sm">
				{t('access.loading')}
			</p>
		);
	}
	const isKnown = problem.kind !== 'other';
	return (
		<Note tone="warning" role="alert">
			<p>{isKnown ? problemText(problem, t) : t('access.loadFailed')}</p>
			{problem.kind !== 'old_version' && (
				<button
					type="button"
					className="text-link focus-visible:ring-accent rounded underline outline-none focus-visible:ring-2"
					onClick={retry}
				>
					{t('access.retry')}
				</button>
			)}
		</Note>
	);
}

/** "Laptop" for a form factor that the core names, the text of the core for a system. */
export function kindText(kind: string | null | undefined, t: TFunction<'dialogs'>): string | null {
	if (!kind) return null;
	const known = ['desktop', 'laptop', 'mobile', 'tablet', 'server'] as const;
	const form = known.find((form) => form === kind.toLowerCase());
	return form ? t(`access.kinds.${form}`) : kind;
}

/** A day in the language of the interface, or null when there is none. */
export function dayText(date: string | number | null | undefined): string | null {
	if (date == null) return null;
	const day = new Date(date);
	return Number.isNaN(day.getTime()) ? null : day.toLocaleDateString(uiLocale(), {dateStyle: 'medium'});
}
