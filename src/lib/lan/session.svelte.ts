import * as net from '$lib/api/lan';
import { pushInfoToast } from '$lib/toast';
import { readable, tr } from './ui';

// Do not persist invitations or credentials in the WebView. The Rust node
// continues checking memberships even while the user is on the Profile page.
class Session {
	status = $state.raw<net.Snapshot | null>(null);
	active = $derived(this.status?.groups.find((g) => g.active));
	incoming = $derived(this.status?.incoming ?? []);
	approvals = $derived(this.status?.outgoing.filter((o) => o.pending) ?? []);
	alerts = $derived(this.incoming.length + this.approvals.length);
	error = $state('');
	pending = $state(false);
	adapters = $state.raw<net.Adapter[]>([]);
	private generation = 0;
	private refreshing = false;
	private shown = new Set<string>();

	private use(info: net.Snapshot | null) {
		this.status = info;
		if (!info) return;
		const actionable = [
			...info.incoming.filter((i) => !i.pending),
			...info.outgoing.filter((i) => i.pending)
		];
		for (const offer of actionable) {
			if (!this.shown.has(offer.id)) {
				const msg = offer.pending
					? tr('Заявка на вступление', 'Membership request')
					: tr('Приглашение в группу', 'Group invitation');
				pushInfoToast({ message: `${msg} · ${offer.groupName} · ${offer.name}` });
			}
		}
		this.shown = new Set(actionable.map((o) => o.id));
		this.error = '';
	}

	async refresh(initialize = false) {
		if (!initialize && (this.refreshing || this.pending)) return;
		const use = ++this.generation;
		this.refreshing = true;
		try {
			const value = await net.status(initialize);
			if (use === this.generation) this.use(value);
		} catch (error) {
			if (use === this.generation) this.error = readable(error);
		} finally {
			this.refreshing = false;
		}
	}

	async interfaces() {
		try {
			this.adapters = await net.adapters();
		} catch (e) {
			this.error = readable(e);
		}
	}

	async act(operation: net.Operation) {
		if (this.pending)
			throw new Error(
				tr('Дождитесь завершения операции.', 'Please wait for the pending operation.')
			);
		this.pending = true;
		++this.generation;
		try {
			const snapshot = await net.group(operation);
			this.use(snapshot);
			return snapshot;
		} finally {
			this.pending = false;
		}
	}

	watch() {
		let closed = false;
		let timer: ReturnType<typeof setTimeout>;
		const poll = async () => {
			await this.refresh();
			if (!closed) timer = setTimeout(poll, this.status ? 1500 : 6000);
		};
		void poll();
		return () => {
			closed = true;
			clearTimeout(timer);
		};
	}
}

export const network = new Session();
