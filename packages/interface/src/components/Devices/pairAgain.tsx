import {dialogManager, useDialog, type UseDialogProps} from '@wingdrive/primitives';

import {PairingModal} from '../modals/PairingModal';

/**
 * Opens the pairing dialog for a device that is paired on one side only: on this one, or,
 * with `isForgottenHere`, on the other one.
 */
export function pairAgain(name: string, isForgottenHere = false): void {
	void dialogManager.create((props: UseDialogProps) => <PairAgain {...props} name={name} isForgottenHere={isForgottenHere} />);
}

/** Opens the pairing dialog for a device that was never paired with this one. Resolves when it closes. */
export function pairDevice(): Promise<void> {
	return dialogManager.create((props: UseDialogProps) => <PairAgain {...props} />);
}

function PairAgain(props: UseDialogProps & {name?: string; isForgottenHere?: boolean}) {
	const dialog = useDialog(props);
	return (
		<PairingModal
			isOpen={dialog.state.open}
			peerName={props.name}
			isForgottenHere={props.isForgottenHere}
			onClose={() => {
				dialogManager.setState(props.id, {open: false});
				dialogManager.remove(props.id);
			}}
		/>
	);
}
