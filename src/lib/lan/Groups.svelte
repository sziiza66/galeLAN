<script lang="ts">
	import { onMount } from 'svelte';
	import { open, save } from '@tauri-apps/plugin-dialog';
	import { writeText } from '@tauri-apps/plugin-clipboard-manager';
	import type { Binding, Group, Member, Offer, Operation, Snapshot } from '$lib/api/lan';
	import { pushInfoToast } from '$lib/toast';
	import Glyph from './Glyph.svelte';
	import Modal from './Modal.svelte';
	import NetworkFields from './NetworkFields.svelte';
	import { network } from './session.svelte';
	import { tr, readable } from './ui';

	type Mode = 'create' | 'settings' | 'join' | 'add' | 'accept' | 'remove' | 'forget';
	let mode = $state<Mode | null>(null);
	let name = $state('');
	let probe = $state('');
	let error = $state('');
	let selectedId = $state('');
	let removing = $state<Member | null>(null);
	let binding = $state<Binding>({ ip: '', adapter: '', port: 37421 });
	let visible = $state(false);
	let checkUpdates = $state(true);
	let clock = $state(Math.floor(Date.now() / 1000));
	let invitationId = $state('');
	const status = $derived(network.status);
	const active = $derived(network.active);
	const groups = $derived(status?.groups ?? []);
	const chosen = $derived(groups.find((g) => g.id === selectedId));
	const invite = $derived(network.incoming.find((i) => i.id === invitationId));
	const owner = $derived(!!active && active.owner === status?.me);
	const outgoing = $derived(status?.outgoing ?? []);
	const nearby = $derived(
		(status?.nearby ?? []).filter((p) => !outgoing.some((o) => o.code === p.code))
	);
	const remaining = $derived(Math.max(0, (status?.discoverableUntil ?? 0) - clock));
	const busy = $derived(network.pending);
	const ready = $derived(!!status?.listening);
	const lockedBinding = $derived(!!active && (mode === 'join' || mode === 'accept'));
	const heading = $derived.by(() => {
		switch (mode) {
			case 'create':
				return tr('Создать группу', 'Create group');
			case 'settings':
				return tr('Настройки группы', 'Group settings');
			case 'join':
				return tr('Вступить в группу', 'Join a group');
			case 'add':
				return tr('Пригласить участника', 'Invite a member');
			case 'accept':
				return tr('Приглашение в группу', 'Group invitation');
			case 'remove':
				return tr('Удалить участника?', 'Remove member?');
			case 'forget':
				return chosen?.owner === status?.me
					? tr('Удалить группу?', 'Delete group?')
					: tr('Забыть группу?', 'Forget group?');
			default:
				return '';
		}
	});

	onMount(() => {
		const timer = setInterval(() => (clock = Math.floor(Date.now() / 1000)), 1000);
		return () => clearInterval(timer);
	});
	function close() {
		mode = null;
		error = '';
		probe = '';
	}
	function defaults(g?: Group) {
		const a = network.adapters[0];
		binding = g ? { ...g.binding } : { ip: a?.ip ?? '', adapter: a?.adapter ?? '', port: 37421 };
		visible = g?.visible ?? false;
		checkUpdates = g?.checkUpdates ?? true;
	}
	function show(m: Mode, g?: Group) {
		error = '';
		probe = '';
		selectedId = g?.id ?? '';
		if (m === 'join' || m === 'create' || m === 'settings' || m === 'accept') {
			void network.interfaces();
			defaults(m === 'settings' ? g : m === 'create' ? undefined : active);
			if (m === 'create' || m === 'accept') {
				visible = false;
				checkUpdates = true;
			}
		}
		if (m === 'create') name = '';
		if (!active && m === 'join' && status?.listening) {
			const [ip, port] = status.listening.split(':');
			const a = network.adapters.find((a) => a.ip === ip);
			if (a) binding = { ip, port: Number(port), adapter: a.adapter };
		}
		mode = m;
	}
	function receive(o: Offer) {
		invitationId = o.id;
		show('accept');
		if (!active && o.address) {
			const [here, port] = status?.listening?.split(':') ?? [];
			const ip = o.address.split(':')[0];
			const a =
				network.adapters.find((item) => item.ip === here) ??
				network.adapters.find((item) => item.ip.split('.')[0] === ip.split('.')[0]);
			if (a)
				binding = {
					...binding,
					adapter: a.adapter,
					ip: a.ip,
					port: port ? Number(port) : binding.port
				};
		}
	}
	async function run(op: Operation, done?: string): Promise<Snapshot | undefined> {
		if (busy) return;
		error = '';
		try {
			const info = await network.act(op);
			if (done) pushInfoToast({ message: done });
			return info;
		} catch (e) {
			error = readable(e);
		}
	}
	function settings() {
		return { binding: { ...binding }, visible, checkUpdates };
	}
	async function submit() {
		let result;
		if (mode === 'create') {
			result = await run(
				{ type: 'create', name: name.trim(), ...settings() },
				tr('Группа создана', 'Group created')
			);
		} else if (mode === 'settings' && chosen) {
			result = await run(
				{ type: 'settings', group: chosen.id, ...settings() },
				tr('Настройки сохранены', 'Settings saved')
			);
		} else if (mode === 'join') {
			result = await run({ type: 'discover', binding: { ...binding } });
			return;
		} else if (mode === 'accept' && invite) {
			result = await run({ type: 'accept', id: invite.id, ...settings() });
			if (result?.incoming.some((i) => i.id === invitationId && i.pending)) return;
			if (result?.notice === 'joined')
				pushInfoToast({ message: tr('Вы вступили в группу', 'You joined the group') });
		} else if (mode === 'remove' && active && removing) {
			result = await run(
				{ type: 'remove', group: active.id, peer: removing.id },
				tr('Доступ отозван', 'Access revoked')
			);
		} else if (mode === 'forget' && chosen) {
			result = await run({ type: 'forget', group: chosen.id });
		}
		if (result) close();
	}
	async function loadFile() {
		error = '';
		try {
			const path = await open({
				multiple: false,
				directory: false,
				title: tr('Приглашение в группу', 'Group invitation'),
				filters: [{ name: 'Gale LAN', extensions: ['json'] }]
			});
			if (!path) return;
			const before = network.incoming.map((i) => i.id);
			const info = await run({ type: 'loadFile', path });
			const next = info?.incoming.find((i) => !before.includes(i.id));
			if (next) receive(next);
		} catch (e) {
			error = readable(e);
		}
	}
	async function exportFile() {
		try {
			const path = await save({
				title: tr('Сохранить приглашение', 'Save invitation'),
				defaultPath: 'invite-' + Date.now() + '.gale.json',
				filters: [{ name: 'Gale LAN', extensions: ['json'] }]
			});
			if (path)
				await run(
					{ type: 'saveFile', path },
					tr('Приглашение действует 10 минут', 'Invitation is valid for 10 minutes')
				);
		} catch (e) {
			error = readable(e);
		}
	}
	async function findPeer() {
		const raw = probe.trim();
		if (!raw) {
			return;
		}
		const addr = raw.includes(':') ? raw : raw + ':37421';
		if (
			!/^(?:\d{1,3}\.){3}\d{1,3}:\d{1,5}$/.test(addr) ||
			addr
				.split(':')[0]
				.split('.')
				.some((b) => Number(b) > 255) ||
			Number(addr.split(':')[1]) > 65535
		) {
			error = tr(
				'Укажите IPv4 и порт, например 192.168.1.15:37421.',
				'Enter an IPv4 address and port, e.g. 192.168.1.15:37421.'
			);
			return;
		}
		if (
			await run({ type: 'probe', address: addr }, tr('Запрос отправлен на ', 'Contacting ') + addr)
		)
			probe = '';
	}
	function chooseActive(g: Group) {
		if (!g.active) void run({ type: 'select', group: g.id });
	}
	async function copyId(id: string) {
		try {
			await writeText(id);
			pushInfoToast({ message: tr('UUID группы скопирован', 'Group UUID copied') });
		} catch (e) {
			error = readable(e);
		}
	}
	function started() {
		return mode === 'join' && remaining > 0;
	}
</script>

{#snippet preferences()}
	<label class="ln-check"
		><input type="checkbox" bind:checked={visible} /><span
			><b>{tr('Показывать мой репозиторий в этой группе', 'Show my repository in this group')}</b>
			<small
				>{tr(
					'Участники смогут читать весь опубликованный каталог и историю версий.',
					'Members can read your entire published catalog and version history.'
				)}</small
			></span
		></label
	>
	<label class="ln-check"
		><input type="checkbox" bind:checked={checkUpdates} /><span
			>{tr('Проверять обновления подписок', 'Check subscriptions for updates')}</span
		></label
	>
{/snippet}

{#snippet findByIp()}
	<form
		class="ln-row ln-endfield"
		onsubmit={(e) => {
			e.preventDefault();
			void findPeer();
		}}
	>
		<label class="ln-field ln-grow"
			>{tr('IP и порт друга', 'Peer IP and port')}<input
				placeholder="192.168.1.15:37421"
				bind:value={probe}
				spellcheck="false"
			/></label
		>
		<button class="ln-btn" type="submit" disabled={busy || !probe.trim()}
			><Glyph name="search" />{tr('Найти', 'Find')}</button
		>
	</form>
{/snippet}

{#snippet inbox(o: Offer)}
	<div class="ln-callout">
		<div class="ln-row ln-wrap ln-between">
			<div class="ln-grow"><strong>{o.groupName}</strong><small>{o.name} · {o.address}</small></div>
			<button type="button" class="ln-btn primary small" disabled={busy} onclick={() => receive(o)}
				>{o.pending ? tr('Ожидание', 'Waiting') : tr('Рассмотреть', 'Review')}<Glyph
					name="right"
					size={15}
				/></button
			>
		</div>
	</div>
{/snippet}

{#snippet sent(o: Offer)}
	<div class="ln-frame ln-space">
		<div class="ln-row ln-between ln-wrap">
			<span class="ln-grow"
				><strong>{o.name ?? tr('Приглашение из файла', 'File invitation')}</strong>
				<small
					>{o.address ?? tr('Одно устройство', 'One device')} · {tr('до', 'until')}
					{new Date(o.expiresAt * 1000).toLocaleTimeString([], {
						hour: '2-digit',
						minute: '2-digit'
					})}</small
				></span
			>
			{#if o.pending && o.code}
				{@const code = o.code}
				<button
					type="button"
					class="ln-btn primary small"
					disabled={busy}
					onclick={() => run({ type: 'approve', id: o.id, code })}
					>{tr('Одобрить', 'Approve')}</button
				>
			{/if}
			<button
				type="button"
				class="ln-btn small"
				disabled={busy}
				onclick={() => run({ type: 'cancel', id: o.id })}
				>{o.pending ? tr('Отклонить', 'Decline') : tr('Отозвать', 'Revoke')}</button
			>
		</div>
		{#if o.code}<span class="ln-small"
				>{tr('Сверьте отпечаток', 'Compare fingerprint')} · <code>{o.code}</code></span
			>{/if}
		{#if o.approved}<small
				>{tr('Ожидаем подтверждения на втором ПК', 'Waiting for the other device')}</small
			>{/if}
	</div>
{/snippet}

{#snippet connection()}
	<div class="ln-row ln-between ln-wrap">
		<div class="ln-row ln-grow">
			<span class="ln-glyph"><Glyph name="pc" size={20} /></span>
			<span
				><b>{status?.name}</b>
				<small
					>{status?.listening ??
						(active || remaining
							? tr('Подключение…', 'Connecting…')
							: tr('Сеть выключена', 'Network inactive'))}</small
				>
			</span>
		</div>
		{#if active}
			<button
				class="ln-btn small"
				type="button"
				disabled={busy}
				onclick={() => show('settings', active)}
				><Glyph name="gear" size={16} />{tr('Настройки', 'Settings')}</button
			>
		{/if}
	</div>
{/snippet}

<section class="ln-groups ln-column" aria-label={tr('Группы', 'Groups')}>
	<div class="ln-row ln-between ln-wrap">
		<h2>{tr('Группы', 'Groups')} <span class="ln-count">{groups.length}</span></h2>
		<div class="ln-row ln-wrap">
			<button type="button" class="ln-btn" disabled={busy} onclick={() => show('join')}
				><Glyph name="link" />{tr('Вступить', 'Join')}</button
			>
			<button type="button" class="ln-btn primary" disabled={busy} onclick={() => show('create')}
				><Glyph name="plus" />{tr('Создать группу', 'Create group')}</button
			>
		</div>
	</div>
	{#if error && !mode}<div class="ln-error" role="alert">{error}</div>{/if}
	{#if status?.error}<div class="ln-error">{readable(status.error)}</div>{/if}
	{#if status?.notice === 'removed'}<p class="ln-error">
			{tr('Создатель отозвал ваше членство.', 'Your membership was revoked.')}
		</p>
	{:else if status?.notice === 'denied'}<p class="ln-error">
			{tr('Заявка отклонена или приглашение отозвано.', 'Request declined or invitation revoked.')}
		</p>
	{:else if status?.notice === 'expired'}<p class="ln-error">
			{tr('Приглашение истекло. Запросите новое.', 'This invitation expired. Ask for a new one.')}
		</p>{/if}
	<div class="ln-scroll ln-column">
		{#if active}
			{@const g = active}
			<div class="ln-active-group ln-row ln-between ln-wrap">
				<div class="ln-row ln-grow">
					<span class="ln-dot green"></span>
					<div class="ln-grow">
						<h3>{g.name}</h3>
						<small
							>{tr('Активная группа', 'Active group')} · {g.owner === status?.me
								? tr('Вы создатель', 'You are the owner')
								: g.members.find((m) => m.id === g.owner)?.name}</small
						>
					</div>
				</div>
				<button
					type="button"
					class="ln-icon"
					title={tr('Копировать UUID группы', 'Copy group UUID')}
					aria-label={tr('Копировать UUID группы', 'Copy group UUID')}
					onclick={() => copyId(g.id)}><Glyph name="copy" /></button
				>
				<button
					type="button"
					class="ln-btn small"
					disabled={busy}
					onclick={() => show('settings', g)}
					><Glyph name="gear" size={16} />{tr('Настройки', 'Settings')}</button
				>
			</div>
		{/if}
		{#if network.incoming.length}
			<h3>{tr('Входящие приглашения', 'Invitations')}</h3>
			{#each network.incoming as o (o.id)}{@render inbox(o)}{/each}
		{:else if remaining}
			<button type="button" class="ln-callout ln-row" onclick={() => show('join')}
				><Glyph name="radio" />{tr('Вас видно ещё', 'Discoverable for')}
				{remaining}
				{tr('с', 's')}</button
			>
		{/if}
		{#if !groups.length}
			<div class="ln-welcome">
				<svg
					aria-hidden="true"
					viewBox="0 0 170 76"
					width="170"
					height="76"
					fill="none"
					stroke="currentColor"
					stroke-width="2.4"
					stroke-linejoin="round"
					stroke-linecap="round"
				>
					<g opacity=".7"
						><rect x="4" y="34" width="43" height="27" rx="4" /><path
							d="M25 62v6m-10 1h21m108-7v6m-10 1h20"
						/><rect x="122" y="34" width="43" height="27" rx="4" /></g
					>
					<path d="M25 27v-8h28m63 0h28v8M56 48h58" stroke-dasharray="3 5" />
					<g class="ln-highlight"
						><rect x="61" y="4" width="47" height="29" rx="4" /><path
							d="M84 33v6m-9 0h18m-15-20 5 5 9-11"
						/><circle cx="84" cy="48" r="3" fill="currentColor" /></g
					>
				</svg>
				<h2>{tr('Свяжите компьютеры друзей', 'Connect your friends’ computers')}</h2>
				<p>
					{tr(
						'Создайте группу или вступите по приглашению. Gale запомнит участников и подключится к ним при следующем запуске.',
						'Create a group or accept an invitation. Gale will remember the members and reconnect when you start the app.'
					)}
				</p>
				<button type="button" class="ln-btn" disabled={busy} onclick={loadFile}
					><Glyph name="file" />{tr('Открыть приглашение из файла', 'Open invitation file')}</button
				>
			</div>
			<div class="ln-frame">{@render connection()}</div>
		{/if}
		{#each groups as g (g.id)}
			{#if g.active}
				<div class="ln-row ln-between ln-wrap">
					<span class="ln-heading">{tr('Участники', 'Members')} · {g.members.length}</span>
					{#if owner}
						<button
							type="button"
							class="ln-btn small"
							disabled={!ready || busy}
							onclick={() => show('add')}
							><Glyph name="plus" size={16} />{tr('Пригласить', 'Invite')}{#if nearby.length}<span
									class="ln-count">{nearby.length}</span
								>{/if}</button
						>
					{/if}
				</div>
				<div class="ln-list">
					{#each [...g.members].sort((a, b) => Number(b.id === g.owner) - Number(a.id === g.owner) || a.name.localeCompare(b.name)) as member (member.id)}
						{@const self = member.id === status?.me}
						<div class="ln-member ln-row">
							<div class="ln-glyph">
								<Glyph name="pc" size={19} /><span class="ln-dot" class:green={member.online}
								></span>
							</div>
							<div class="ln-grow">
								<strong>{member.name}</strong>{#if self}<span class="ln-muted">
										· {tr('Вы', 'You')}</span
									>{/if}
								{#if member.id === g.owner}<span class="ln-chip">{tr('Создатель', 'Owner')}</span
									>{/if}
								<small>{member.address ?? tr('Не в сети', 'Offline')}</small>
							</div>
							{#if self}
								<span
									class="ln-secondary ln-small ln-row"
									title={tr('Видимость в этой группе', 'Visibility in this group')}
									><Glyph name={g.visible ? 'visibility' : 'off'} size={16} />{g.visible
										? tr('Каталог виден', 'Visible')
										: tr('Каталог скрыт', 'Hidden')}</span
								>
							{:else}
								<span class="ln-small ln-muted"
									>{member.online ? tr('В сети', 'Online') : tr('Не в сети', 'Offline')}</span
								>
								{#if owner}<button
										type="button"
										class="ln-icon ln-danger"
										disabled={busy}
										aria-label={tr('Удалить ', 'Remove ') + member.name}
										title={tr('Удалить из группы', 'Remove from group')}
										onclick={() => {
											removing = member;
											show('remove', g);
										}}><Glyph name="remove" size={17} /></button
									>{/if}
							{/if}
						</div>
					{/each}
				</div>
				<details class="ln-manual">
					<summary>{tr('Найти участника по IP', 'Find a member by IP')}</summary>
					{@render findByIp()}
				</details>
				{#if owner && outgoing.length}
					<h3>{tr('Приглашения и заявки', 'Invitations and requests')}</h3>
					{#each outgoing as o (o.id)}{@render sent(o)}{/each}
				{/if}
				{#if g.members.length === 1 && owner && !outgoing.length}
					<p class="ln-tip">
						{tr(
							'Пусть друг нажмёт «Вступить» и включит обнаружение. Затем нажмите «Пригласить» или сохраните приглашение в файл.',
							'Ask your friend to choose Join and enable discovery. Then choose Invite or save an invitation file.'
						)}
					</p>
				{/if}
			{:else}
				<div class="ln-frame ln-row ln-wrap">
					<span class="ln-dot"></span>
					<div class="ln-grow">
						<strong>{g.name}</strong><small
							>{tr('Участники', 'Members')} · {g.members.length} · {g.owner === status?.me
								? tr('Вы создатель', 'You are the owner')
								: g.members.find((m) => m.id === g.owner)?.name}</small
						>
					</div>
					<button type="button" class="ln-btn small" disabled={busy} onclick={() => chooseActive(g)}
						>{tr('Сделать активной', 'Activate')}</button
					>
					<button
						type="button"
						class="ln-icon"
						disabled={busy}
						aria-label={tr('Настройки группы', 'Group settings')}
						onclick={() => show('settings', g)}><Glyph name="gear" size={17} /></button
					>
				</div>
			{/if}
		{/each}
		{#if groups.length && !active}<p class="ln-muted ln-small">
				{tr(
					'Выберите одну группу для подключения. Остальные останутся на паузе.',
					'Activate a group to connect. The others will stay paused.'
				)}
			</p>{/if}
	</div>
</section>

{#if mode}
	<Modal title={heading} {close} {busy}>
		{#if mode === 'create' || mode === 'settings'}
			<form
				class="ln-column"
				onsubmit={(e) => {
					e.preventDefault();
					void submit();
				}}
			>
				{#if mode === 'create'}
					<label class="ln-field"
						>{tr('Название группы', 'Group name')}<input
							data-first
							maxlength="42"
							required
							bind:value={name}
							placeholder={tr('Например, Вечерняя смена', 'For example, Night shift')}
						/></label
					>
				{:else if chosen}
					<div class="ln-row ln-between">
						<strong>{chosen.name}</strong><button
							class="ln-icon"
							type="button"
							aria-label="UUID"
							onclick={() => copyId(chosen.id)}><Glyph name="copy" /></button
						>
					</div>
					<code class="ln-code">{chosen.id}</code>
				{/if}
				<NetworkFields bind:binding />
				{@render preferences()}
				{#if mode === 'create' && active}<p class="ln-tip">
						{tr(
							'При создании группа станет активной. На паузу встанет',
							'Creating this group will pause'
						)} «{active.name}».
					</p>{/if}
				{#if mode === 'settings' && chosen}
					<div class="ln-row ln-wrap ln-rule">
						{#if chosen.active}
							<button
								type="button"
								class="ln-btn small"
								disabled={busy}
								onclick={async () => {
									if (await run({ type: 'select', group: null })) close();
								}}><Glyph name="pause" size={16} />{tr('Отключиться', 'Pause group')}</button
							>
						{/if}
						{#if chosen.owner !== status?.me || chosen.members.length === 1}
							<button type="button" class="ln-link ln-danger" onclick={() => show('forget', chosen)}
								>{chosen.owner === status?.me
									? tr('Удалить группу', 'Delete group')
									: tr('Забыть на этом ПК', 'Forget on this PC')}</button
							>
						{/if}
					</div>
				{/if}
				<div class="ln-end">
					<button class="ln-btn" type="button" disabled={busy} onclick={close}
						>{tr('Отмена', 'Cancel')}</button
					>
					<button
						class="ln-btn primary"
						type="submit"
						disabled={busy || !binding.ip || (mode === 'create' && !name.trim())}
						>{mode === 'create' ? tr('Создать', 'Create') : tr('Сохранить', 'Save')}</button
					>
				</div>
			</form>
		{:else if mode === 'join'}
			<p class="ln-muted">
				{tr(
					'Включите обнаружение, чтобы владелец увидел этот компьютер и отправил приглашение.',
					'Enable discovery so the owner can see this computer and invite you.'
				)}
			</p>
			<NetworkFields bind:binding disabled={started() || lockedBinding} />
			{#if active}<p class="ln-tip">
					{tr(
						'Используется адаптер активной группы. Для смены отключитесь от неё в настройках.',
						'Using the active group adapter. Pause that group to change networks.'
					)}
				</p>{/if}
			{#if remaining > 0}
				<div class="ln-callout ln-row ln-between">
					<span class="ln-row"
						><Glyph name="radio" />{tr('Вас видно ещё', 'Discoverable for')}
						{remaining}
						{tr('с', 's')}</span
					>
					<button
						type="button"
						class="ln-btn small"
						disabled={busy}
						onclick={() => run({ type: 'discover', binding: null })}
						>{tr('Остановить', 'Stop')}</button
					>
				</div>
				{#if status?.listening}<code>{status.name} · {status.listening}</code>{/if}
			{:else}
				<button type="button" class="ln-btn primary" disabled={busy || !binding.ip} onclick={submit}
					><Glyph name="radio" />{tr(
						'Обнаружение на 2 минуты',
						'Enable discovery for 2 minutes'
					)}</button
				>
			{/if}
			{#each network.incoming as o (o.id)}{@render inbox(o)}{/each}
			<button type="button" class="ln-btn" disabled={busy} onclick={loadFile}
				><Glyph name="file" />{tr('Вступить по файлу', 'Join from file')}</button
			>
		{:else if mode === 'add' && active && owner}
			<p class="ln-muted">
				{tr('Доступные компьютеры вне группы', 'Discoverable computers outside this group')}
			</p>
			{#each nearby as candidate (candidate.id)}
				<div class="ln-frame ln-space">
					<div class="ln-row ln-wrap">
						<Glyph name="pc" />
						<div class="ln-grow">
							<strong>{candidate.name}</strong><small>{candidate.address}</small>
						</div>
						<button
							type="button"
							class="ln-btn primary small"
							disabled={busy}
							onclick={() =>
								run(
									{ type: 'invite', peer: candidate.id, code: candidate.code },
									tr('Приглашение доставлено', 'Invitation delivered')
								)}>{tr('Пригласить', 'Invite')}</button
						>
					</div>
					<code>{candidate.code}</code>
				</div>
			{:else}
				<p class="ln-tip">
					{tr(
						'Друг должен выбрать «Вступить» и включить обнаружение. Если компьютер не появился, укажите его адрес вручную или передайте файл.',
						'Your friend must choose Join and enable discovery. If you cannot see them, enter their address or send a file.'
					)}
				</p>
			{/each}
			{#each outgoing as o (o.id)}{@render sent(o)}{/each}
			{@render findByIp()}
			<button type="button" class="ln-btn" disabled={busy || !ready} onclick={exportFile}
				><Glyph name="file" />{tr('Создать файл приглашения', 'Create invitation file')}</button
			>
			<p class="ln-tip">
				{tr(
					'Файл действует 10 минут для одного компьютера. После запроса сверьте отпечаток и подтвердите вступление здесь.',
					'A file is valid for one computer for 10 minutes. Compare the fingerprint with your friend before approving their request here.'
				)}
			</p>
		{:else if mode === 'accept' && invite}
			<div class="ln-frame ln-space">
				<h3>{invite.groupName}</h3>
				<p class="ln-muted">{invite.name} · {invite.address}</p>
				<span>{tr('Сверьте отпечаток с владельцем', 'Compare fingerprint with the owner')}</span
				><code>{invite.code}</code>
			</div>
			{#if invite.pending}
				<div class="ln-callout">
					{tr(
						'Ожидание подтверждения владельца. Можно закрыть это окно.',
						'Waiting for the owner. You can close this dialog.'
					)}
				</div>
			{:else}
				<NetworkFields bind:binding disabled={lockedBinding} />
				{@render preferences()}
				{#if active}<p class="ln-tip">
						{tr(
							'После вступления текущая группа будет поставлена на паузу.',
							'Joining will pause the current group.'
						)}
					</p>{/if}
			{/if}
			<div class="ln-end">
				<button
					type="button"
					class="ln-btn"
					disabled={busy}
					onclick={async () => {
						if (invite && (await run({ type: 'decline', id: invite.id }))) close();
					}}
					>{invite.pending
						? tr('Отменить заявку', 'Cancel request')
						: tr('Отклонить', 'Decline')}</button
				>
				{#if !invite.pending}<button
						type="button"
						disabled={busy || !binding.ip}
						class="ln-btn primary"
						onclick={submit}
						>{invite.fromFile
							? tr('Отправить заявку', 'Request access')
							: tr('Вступить', 'Join')}</button
					>{/if}
			</div>
		{:else if mode === 'accept' && status?.notice === 'joined'}
			<div class="ln-callout ln-row">
				<Glyph name="check" />{tr('Вы в группе', 'You joined')} «{active?.name}»
			</div>
			<div class="ln-end">
				<button type="button" class="ln-btn primary" onclick={close}>{tr('Готово', 'Done')}</button>
			</div>
		{:else if mode === 'remove' && chosen?.active && removing}
			<p>
				{tr('Доступ к группе будет отозван для', 'Revoke group access for')}
				<strong>{removing.name}</strong>?
			</p>
			<p class="ln-tip">
				{tr(
					'Отключённые компьютеры получат изменения при следующем обмене списками.',
					'Offline computers will learn of the change when they next synchronize membership.'
				)}
			</p>
			<div class="ln-end">
				<button type="button" class="ln-btn" onclick={close}>{tr('Отмена', 'Cancel')}</button>
				<button class="ln-btn danger" type="button" disabled={busy} onclick={submit}
					>{tr('Удалить', 'Remove')}</button
				>
			</div>
		{:else if mode === 'forget' && chosen}
			<p class="ln-word">{chosen.name}</p>
			<p class="ln-tip">
				{chosen.owner === status?.me
					? tr(
							'Участников нет. Удаление группы необратимо.',
							'There are no other members. Deletion is permanent.'
						)
					: tr(
							'Это удалит членство только с этого ПК. Для возврата владелец должен удалить старую запись и пригласить вас заново.',
							'This forgets the group locally. To return, the owner must remove the old membership and invite you again.'
						)}
			</p>
			<div class="ln-end">
				<button class="ln-btn" type="button" onclick={close}>{tr('Отмена', 'Cancel')}</button
				><button type="button" class="ln-btn danger" disabled={busy} onclick={submit}
					>{tr('Подтвердить', 'Confirm')}</button
				>
			</div>
		{:else}
			<p class="ln-muted">
				{tr(
					'Действие больше недоступно. Проверьте текущее состояние группы.',
					'This action is no longer available. Check the current group status.'
				)}
			</p>
		{/if}
		{#if error}<div class="ln-error" role="alert">{error}</div>{/if}
		{#if status?.error}<p class="ln-error">{readable(status.error)}</p>{/if}
	</Modal>
{/if}
