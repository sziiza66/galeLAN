import { getIdentifier } from '@tauri-apps/api/app';
import { check, type Update } from '@tauri-apps/plugin-updater';

class UpdateState {
	next: Update | null = $state(null);
	isChecking = $state(false);

	refresh = async () => {
		// An upstream update would replace this fork with stock Gale.
		if (this.isChecking || (await getIdentifier()) !== 'com.kesomannen.gale') return;

		this.isChecking = true;
		this.next = await check();
		this.isChecking = false;
	};
}

const updates = new UpdateState();
export default updates;
