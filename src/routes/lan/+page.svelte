<script lang="ts">
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { goto } from '$app/navigation';
	import * as net from '$lib/api/lan';
	import games from '$lib/state/game.svelte';
	import { network } from '$lib/lan/session.svelte';
	import { tr, readable } from '$lib/lan/ui';
	import Groups from '$lib/lan/Groups.svelte';
	import Repository from '$lib/lan/Repository.svelte';
	import Glyph from '$lib/lan/Glyph.svelte';
	import '$lib/lan/lan.css';

	let subscriptions = $state.raw<net.Manifest[]>([]);
	let error = $state('');
	let loaded = $state(false);
	let initial = $state('groups');
	const info = $derived(network.status);
	const active = $derived(network.active);
	const game = $derived(games.active?.slug ?? '');
	const contacts = $derived(
		active?.members
			.filter((m) => m.id !== info?.me)
			.sort((a, b) => Number(b.online) - Number(a.online) || a.name.localeCompare(b.name)) ?? []
	);
	const chosen = $derived(page.url.searchParams.get('view'));
	const section = $derived.by(() => {
		if (chosen === 'saved' || chosen === 'mine' || chosen === 'groups') return chosen;
		if (chosen && contacts.some((m) => m.id === chosen)) return chosen;
		if (chosen || (!active && initial !== 'mine')) return 'groups';
		return initial === 'mine' || contacts.some((m) => m.id === initial) ? initial : 'groups';
	});
	const count = $derived(subscriptions.filter((m) => m.game === game).length);
	const updates = $derived(
		subscriptions.filter(
			(m) =>
				m.game === game &&
				contacts.some(
					(c) =>
						c.repositoryUuid === m.repositoryUuid &&
						c.profiles.some((p) => p.profileUuid === m.profileUuid && p.revision > m.revision)
				)
		).length
	);
	const tabs = $derived([
		{
			id: 'mine',
			title: tr('Мой репозиторий', 'My repository'),
			icon: 'storage' as const,
			n: 0,
			mark: false
		},
		{
			id: 'saved',
			title: tr('Подписки', 'Subscriptions'),
			icon: 'subscribed' as const,
			n: updates || count,
			mark: updates > 0
		},
		{
			id: 'groups',
			title: tr('Группы', 'Groups'),
			icon: 'group' as const,
			n: network.alerts,
			mark: network.alerts > 0
		}
	]);
	async function refreshSubscriptions() {
		try {
			subscriptions = await net.subscriptions();
		} catch (e) {
			error = readable(e);
		}
	}
	async function load() {
		error = '';
		await Promise.all([network.refresh(true), network.interfaces(), refreshSubscriptions()]);
		initial =
			active && !network.alerts
				? (contacts.find((m) => m.online && m.repositoryUuid)?.id ?? 'mine')
				: 'groups';
		loaded = true;
	}
	onMount(() => {
		void load();
	});
	function navigate(view: string) {
		void goto('/lan?view=' + encodeURIComponent(view), {
			keepFocus: true,
			noScroll: true,
			replaceState: true
		});
	}
</script>

<section class="gln ln-page" aria-label={tr('Локальная сеть', 'Local network')}>
	<header class="ln-row ln-between ln-pagehead">
		<div class="ln-row ln-wrap ln-grow">
			<h1>{tr('Локальная сеть', 'Local network')}</h1>
			{#if info?.clientVersion}
				<span
					class="ln-build"
					title={tr(
						'Версия этого клиента. Сравните с версией друга.',
						'Local client version. Compare it with your friend’s version.'
					)}>Gale LAN {info.clientVersion}</span
				>
			{/if}
		</div>
		{#if active}
			<button
				class="ln-current ln-row"
				type="button"
				onclick={() => navigate('groups')}
				title={tr('Управление группами', 'Manage groups')}
			>
				<span class="ln-dot green"></span><span class="ln-cut">{active.name}</span>
				<span class="ln-muted ln-small"
					>{active.members.filter((m) => m.online).length}/{active.members.length}</span
				>
				<Glyph name="chevron" size={16} />
			</button>
		{:else if info}<span class="ln-row ln-muted ln-small"><Glyph name="pc" />{info.name}</span>{/if}
	</header>
	{#if error || network.error}
		<div class="ln-error ln-row ln-between">
			<span>{error || network.error}</span><button type="button" class="ln-btn" onclick={load}
				>{tr('Повторить', 'Retry')}</button
			>
		</div>
	{/if}
	{#if !loaded}<div class="ln-progress" role="status">
			{tr('Чтение настроек…', 'Reading settings…')}
		</div>
	{:else if info}
		<div class="ln-work">
			<nav class="ln-sources" aria-label={tr('Источники LAN', 'LAN sources')}>
				{#each tabs as tab}
					<button
						type="button"
						class="ln-source-row"
						aria-current={section === tab.id ? 'page' : undefined}
						onclick={() => navigate(tab.id)}
					>
						<Glyph name={tab.icon} size={19} /><span class="ln-grow">{tab.title}</span>
						{#if tab.n}<span class="ln-count" class:ln-highlight={tab.mark}>{tab.n}</span>{/if}
					</button>
				{/each}
				<div class="ln-line"></div>
				<div class="ln-navtitle">{tr('Компьютеры', 'Computers')}</div>
				<div class="ln-scroll ln-devices">
					{#each contacts as peer (peer.id)}
						<button
							type="button"
							class="ln-source-row"
							aria-current={section === peer.id ? 'page' : undefined}
							onclick={() => navigate(peer.id)}
						>
							<span class="ln-glyph"
								><Glyph name="pc" size={20} /><span class="ln-dot" class:green={peer.online}
								></span></span
							>
							<span class="ln-grow"
								><span class="ln-cut">{peer.name}</span>
								<small
									>{!peer.online
										? tr('Не в сети', 'Offline')
										: peer.repositoryUuid
											? peer.address
											: tr('Репозиторий скрыт', 'Repository hidden')}</small
								></span
							>
						</button>
					{:else}
						<p class="ln-sidehint">
							{active
								? tr('В группе пока только вы', 'No other members yet')
								: tr('Нет активной группы', 'No active group')}
						</p>
					{/each}
				</div>
				{#if network.alerts && section !== 'groups'}<button
						type="button"
						class="ln-link ln-small"
						onclick={() => navigate('groups')}
						>{tr('Открыть приглашения', 'Open invitations')}</button
					>{/if}
				<div class="ln-navfoot">
					<Glyph name={info.listening ? 'radio' : 'pc'} size={16} />
					<span class="ln-word">{info.listening ?? tr('Нет подключения', 'Not connected')}</span>
				</div>
			</nav>
			{#if section === 'groups'}
				<Groups />
			{:else if game}
				{#key game + '/' + section + '/' + (active?.id ?? 'local')}
					<Repository {game} {section} {subscriptions} {refreshSubscriptions} />
				{/key}
			{/if}
		</div>
	{/if}
</section>
