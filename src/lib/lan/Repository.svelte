<script lang="ts">
	import { onMount, untrack } from 'svelte';
	import { goto } from '$app/navigation';
	import { writeText } from '@tauri-apps/plugin-clipboard-manager';
	import * as net from '$lib/api/lan';
	import { localMod } from '$lib/api/profile/import';
	import profiles from '$lib/state/profile.svelte';
	import games from '$lib/state/game.svelte';
	import { pushInfoToast } from '$lib/toast';
	import { bytes, keyFor, modCount, readable, tr, version } from './ui';
	import { network } from './session.svelte';
	import { publishArchives } from './catalog';
	import Publish from './Publish.svelte';
	import ProfileCard from './ProfileCard.svelte';
	import DependencyNotice from './DependencyNotice.svelte';
	import InstallConfigs from './InstallConfigs.svelte';
	import Modal from './Modal.svelte';
	import Glyph from './Glyph.svelte';

	let {
		game,
		section,
		subscriptions,
		refreshSubscriptions
	}: {
		game: string;
		section: string;
		subscriptions: net.Manifest[];
		refreshSubscriptions: () => Promise<void>;
	} = $props();
	type Row = {
		summary: net.ProfileSummary;
		repositoryUuid: string;
		member?: net.Member;
		cached?: net.Manifest;
	};
	type Dialog =
		| 'draft'
		| 'upload'
		| 'lookup'
		| 'zip'
		| 'download'
		| 'remove'
		| 'install'
		| 'installed'
		| 'history';
	let mode = $state<Dialog | null>(null);
	let buildTarget = $state.raw<net.Manifest | null>(null);
	let removal = $state.raw<net.Manifest | null>(null);
	let unavailable = $state(false);
	let tab = $state<'profiles' | 'mods'>('profiles');
	let catalog = $state.raw<net.Catalog | null>(null);
	let preview = $state.raw<net.Plan | null>(null);
	let openProfile = $state.raw<net.Manifest | null>(null);
	let edit = $state.raw<net.Manifest | null>(null);
	let history = $state.raw<net.Manifest | null>(null);
	let selectedPackage = $state.raw<net.Package | null>(null);
	let cachedPath = $state('');
	let selectedSource = $state.raw<net.Source | null>(null);
	let imports = $state.raw<Record<string, string>>({});
	let target = $state('');
	let name = $state('');
	let installedId = $state<number | null>(null);
	let installConfigs = $state.raw<net.ConfigInstall | null>(null);
	let filter = $state('');
	let busy = $state('');
	let error = $state('');
	let archiveSource = $state<number | null>(null);
	let started = false;
	let serial = 0;
	const mine = $derived(section === 'mine');
	const saved = $derived(section === 'saved');
	const active = $derived(network.active);
	const member = $derived(active?.members.find((m) => m.id === section));
	const remote = $derived(!!member?.online && !!member.repositoryUuid);
	const packages = $derived(catalog?.packages.filter((p) => p.game === game).toReversed() ?? []);
	const shelf = $derived(subscriptions.filter((m) => m.game === game));
	const rows = $derived.by((): Row[] => {
		if (saved) {
			return shelf.map((m) => {
				const owner = active?.members.find(
					(a) => a.repositoryUuid === m.repositoryUuid && a.id !== network.status?.me
				);
				const published = owner?.profiles.find((p) => p.profileUuid === m.profileUuid);
				const summary = published ?? {
					profileUuid: m.profileUuid,
					game: m.game,
					name: m.name,
					revision: m.revision,
					modCount: m.mods.length
				};
				return { summary, repositoryUuid: m.repositoryUuid, member: owner, cached: m };
			});
		}
		const id = catalog?.repositoryUuid;
		if (!catalog || !id) return [];
		return catalog.profiles
			.filter((p) => p.game === game)
			.map((summary) => ({
				summary,
				repositoryUuid: id,
				member,
				cached: shelf.find((c) => c.repositoryUuid === id && c.profileUuid === summary.profileUuid)
			}));
	});
	const shown = $derived(
		rows.filter(
			(r) =>
				!filter ||
				r.summary.name.toLowerCase().includes(filter.toLowerCase()) ||
				r.summary.profileUuid.toLowerCase().includes(filter.toLowerCase())
		)
	);
	const files = $derived(
		packages.filter((p) => p.name.toLowerCase().includes(filter.toLowerCase()))
	);
	const current = $derived(
		openProfile ? shelf.find((c) => openProfile && keyFor(c) === keyFor(openProfile)) : undefined
	);
	const ownerName = $derived(
		mine
			? network.status?.name
			: active?.members.find((m) => m.repositoryUuid === openProfile?.repositoryUuid)?.name
	);
	const locked = $derived(Boolean(busy));
	const ready = $derived(!mine && !saved ? remote : true);
	const endpointKey = $derived([active?.id, member?.id, member?.repositoryUuid, remote].join('/'));
	const revisions = $derived(
		(saved ? active?.members : member ? [member] : [])
			?.map((m) =>
				[
					m.id,
					m.repositoryUuid,
					saved ? null : m.publishedReleases,
					...m.profiles.map((p) => p.profileUuid + '-' + p.revision)
				].join('/')
			)
			.join(',') ?? ''
	);
	let latest = $state('');
	let priorEndpoint = $state('');

	onMount(() => {
		started = true;
		priorEndpoint = endpointKey;
		latest = revisions;
		void run(tr('Загрузка каталога…', 'Loading catalog…'), () => refresh(false));
		return () => {
			serial++;
			started = false;
		};
	});

	$effect(() => {
		const key = endpointKey,
			versionKey = revisions;
		if (!started || mine || locked || mode) return;
		if (key !== priorEndpoint) {
			priorEndpoint = key;
			latest = versionKey;
			untrack(() => {
				reset();
				void run(tr('Загрузка каталога…', 'Loading catalog…'), () => refresh(false));
			});
		} else if (versionKey !== latest) {
			latest = versionKey;
			untrack(() => {
				void run(tr('Проверка обновлений…', 'Checking updates…'), () => refresh(true));
			});
		}
	});

	function reset() {
		openProfile = null;
		unavailable = false;
		preview = null;
		selectedSource = null;
		cachedPath = '';
		error = '';
		mode = null;
	}

	async function run(label: string, fn: () => Promise<void>) {
		if (busy) return;
		busy = label;
		error = '';
		try {
			await fn();
		} catch (e) {
			if (started) error = readable(e);
		} finally {
			busy = '';
		}
	}

	function sourceFor(peer?: net.Member): net.Source {
		if (!peer?.online || !peer.repositoryUuid || !active)
			throw Error(tr('Нет подключения к владельцу.', 'Owner is not connected.'));
		return { group: active.id, peer: peer.id };
	}

	async function readProfile(row: Row, force = false) {
		const id = row.summary.profileUuid;
		const key = row.repositoryUuid + '/' + id;
		if (!force && openProfile && keyFor(openProfile) === key) {
			reset();
			return;
		}
		const currentSerial = serial;
		let detail: net.Manifest;
		let plan: net.Plan | null = null;
		let src: net.Source | null = null;
		let useCached = false;
		if (mine) detail = await net.profile(id);
		else if (row.member?.online && row.member.repositoryUuid) {
			const removed = saved && !row.member.profiles.some((p) => p.profileUuid === id);
			if (removed && row.cached) {
				detail = row.cached;
				useCached = true;
			} else {
				try {
					src = sourceFor(row.member);
					plan = await net.preview(src, id);
					detail = plan.manifest;
				} catch (e) {
					if (!row.cached) throw e;
					detail = row.cached;
					src = null;
					useCached = true;
				}
			}
		} else if (row.cached) detail = row.cached;
		else throw Error(tr('Владелец отключился.', 'Owner disconnected.'));
		if (keyFor(detail) !== key || detail.game !== game)
			throw Error(tr('Изменился источник сборки.', 'Profile source changed.'));
		if (!started || currentSerial !== serial) return;
		unavailable = useCached;
		openProfile = detail;
		preview = plan;
		selectedSource = src;
	}

	async function refresh(keep = true) {
		const token = ++serial;
		if (!saved) {
			if (!mine && !remote) {
				catalog = null;
				reset();
				return;
			}
			const value = mine ? await net.catalog() : await net.browse(sourceFor(member));
			if (!started || token !== serial) return;
			if (!mine && member?.repositoryUuid !== value.repositoryUuid)
				throw Error(tr('Репозиторий изменился.', 'Repository changed.'));
			catalog = value;
		}
		if (saved || !mine) await refreshSubscriptions();
		if (!started || token !== serial) return;
		const prior = openProfile;
		if (keep && prior) {
			const row = rows.find(
				(r) =>
					r.summary.profileUuid === prior.profileUuid && r.repositoryUuid === prior.repositoryUuid
			);
			if (row) await readProfile(row, true);
			else reset();
		}
		if (saved) {
			const pairs = await Promise.all(
				profiles.list
					.filter((p) => !p.missing)
					.map(async (p) => [await net.origin(p.id), p.name] as const)
			);
			const map: Record<string, string> = {};
			for (const [origin, title] of pairs)
				if (origin) map[keyFor(origin) + '/' + origin.revision] = title;
			imports = map;
		}
	}

	function updateList() {
		void run(tr('Обновление…', 'Refreshing…'), async () => {
			await network.refresh();
			await refresh();
		});
	}

	function switchTab(next: 'profiles' | 'mods') {
		tab = next;
		filter = '';
		reset();
	}

	function close() {
		mode = null;
		buildTarget = null;
		removal = null;
		error = '';
		target = '';
	}
	function afterPublish(m: net.Manifest) {
		close();
		switchTab('profiles');
		openProfile = m;
		edit = null;
		pushInfoToast({ message: m.name + ' · ' + version(m.revision) });
		void run(tr('Обновление…', 'Refreshing…'), () => refresh(false));
	}

	function lookup() {
		const id = target.trim().toLowerCase();
		const found = rows.find((r) => r.summary.profileUuid.toLowerCase() === id);
		if (!found) {
			error = tr(
				'Сборки с таким UUID нет в этом репозитории и игре.',
				'UUID not found for this repository and game.'
			);
			return;
		}
		void run(tr('Открываю сборку…', 'Opening profile…'), async () => {
			await readProfile(found, true);
			filter = '';
			close();
		});
	}
	function suggestName(m: net.Manifest) {
		const base =
			m.name
				.replace(/[\\/:*?"<>|]/g, '-')
				.trim()
				.slice(0, 55) || 'LAN';
		const suggestion = base + ' (' + m.revision + ')';
		let candidate = suggestion;
		let n = 2;
		while (profiles.list.some((p) => p.name.toLowerCase() === candidate.toLowerCase()))
			candidate = suggestion + ' ' + n++;
		return candidate;
	}
	function confirmRemoval(m: net.Manifest) {
		removal = m;
		error = '';
		mode = 'remove';
	}
	function removeProfile() {
		const m = removal;
		if (!m) return;
		void run(
			mine
				? tr('Удаление сборки…', 'Deleting publication…')
				: tr('Отмена подписки…', 'Unsubscribing…'),
			async () => {
				if (mine) await net.deleteProfile(m);
				else await net.unsubscribe(m);
				if (!started) return;
				close();
				reset();
				pushInfoToast({
					message:
						(mine
							? tr('Сборка удалена', 'Publication deleted')
							: tr('Подписка отменена', 'Unsubscribed')) +
						' · ' +
						m.name
				});
				await refresh(false);
			}
		);
	}

	function beginInstall(m: net.Manifest) {
		buildTarget = m;
		installConfigs = null;
		name = suggestName(m);
		mode = 'install';
		error = '';
	}
	function pull() {
		if (!preview || !selectedSource) return;
		const plan = preview,
			src = selectedSource;
		void run(tr('Получение и проверка файлов…', 'Receiving and verifying files…'), async () => {
			const result = await net.pull(src, plan.manifest);
			await refreshSubscriptions();
			if (!started) return;
			preview = null;
			openProfile = result.manifest;
			beginInstall(result.manifest);
		});
	}
	function install() {
		if (!buildTarget) return;
		const m = buildTarget;
		void run(tr('Создание профиля…', 'Creating profile…'), async () => {
			installedId = await net.installCopy(m, name.trim(), installConfigs);
			imports = { ...imports, [keyFor(m) + '/' + m.revision]: name.trim() };
			await profiles.refresh();
			if (started) mode = 'installed';
		});
	}
	async function goToCopy() {
		const index = profiles.list.findIndex((p) => p.id === installedId);
		if (index < 0) {
			error = tr('Профиль не найден.', 'Profile not found.');
			return;
		}
		await run(tr('Открываю…', 'Opening…'), async () => {
			await profiles.setActive(index);
			await goto('/');
		});
	}
	function addZips() {
		void run(tr('Проверка ZIP…', 'Checking ZIPs…'), async () => {
			try {
				await publishArchives(game);
				close();
			} finally {
				await refresh(false);
			}
		});
	}
	function single() {
		if (!selectedPackage || !member) return;
		const pkg = selectedPackage;
		void run(tr('Проверка файла…', 'Verifying file…'), async () => {
			const path = await net.fetchPackage(sourceFor(member), pkg);
			if (cachedPath) {
				if (
					!started ||
					games.active?.slug !== game ||
					profiles.activeId !== archiveSource ||
					profiles.activeInstallAndConfigLocked
				)
					throw Error(
						tr(
							'Выбранный профиль изменился или заблокирован.',
							'The selected profile changed or is locked.'
						)
					);
				await localMod(path);
				pushInfoToast({ message: tr('Установлен ', 'Installed ') + pkg.name });
				close();
			} else {
				cachedPath = path;
				archiveSource = profiles.activeId;
			}
		});
	}
	async function copy(value: string) {
		try {
			await writeText(value);
			pushInfoToast({ message: tr('Скопировано', 'Copied') });
		} catch (e) {
			error = readable(e);
		}
	}
	function showVersion(revision: number) {
		if (!openProfile) return;
		const id = openProfile.profileUuid;
		void run(tr('Загрузка…', 'Loading…'), async () => {
			history = await net.profile(id, revision);
			mode = 'history';
		});
	}
	const title = $derived.by(() => {
		switch (mode) {
			case 'lookup':
				return tr('Сборка по UUID', 'Find profile by UUID');
			case 'download':
				return tr('Получить сборку', 'Download profile');
			case 'remove':
				return mine
					? tr('Удалить сборку?', 'Delete publication?')
					: tr('Отписаться от сборки?', 'Unsubscribe?');
			case 'install':
				return tr('Собрать профиль из сборки', 'Create profile from collection');
			case 'installed':
				return tr('Профиль создан', 'Profile created');
			case 'zip':
				return mine
					? tr('Версия мода', 'Mod release')
					: cachedPath
						? tr('Установить мод', 'Install mod')
						: tr('Скачать мод', 'Download mod');
			case 'upload':
				return tr('Добавить ZIP', 'Add ZIPs');
			case 'history':
				return tr('История сборки', 'Profile history');
			default:
				return '';
		}
	});
</script>

<section
	class="ln-column ln-repository"
	aria-label={mine
		? tr('Мой репозиторий', 'My repository')
		: saved
			? tr('Подписки', 'Subscriptions')
			: member?.name}
>
	{#if !ready}
		<div class="ln-welcome">
			<span class="ln-glyph"><Glyph name={member?.online ? 'off' : 'pc'} size={30} /></span>
			<h3>{member?.name ?? tr('Нет подключения', 'Disconnected')}</h3>
			<p>
				{member?.online
					? tr('Участник скрыл свой репозиторий.', 'This member has hidden their repository.')
					: tr(
							'Каталог откроется после подключения участника к активной группе.',
							'The catalog will appear when the member connects to this group.'
						)}
			</p>
			<a class="ln-btn" href="/lan?view=saved"
				><Glyph name="subscribed" />{tr('Открыть подписки', 'Open subscriptions')}</a
			>
		</div>
	{:else}
		<div class="ln-row ln-wrap ln-between">
			{#if saved}<h2>
					{tr('Подписки', 'Subscriptions')} <span class="ln-count">{shelf.length}</span>
				</h2>
			{:else}
				<div class="ln-segments">
					<button
						type="button"
						aria-pressed={tab === 'profiles'}
						disabled={locked}
						onclick={() => switchTab('profiles')}
						>{tr('Сборки', 'Profiles')} <span>{rows.length}</span></button
					>
					<button
						type="button"
						aria-pressed={tab === 'mods'}
						disabled={locked}
						onclick={() => switchTab('mods')}
						>{tr('Моды', 'Mods')} <span>{packages.length}</span></button
					>
				</div>
			{/if}
			<div class="ln-row ln-wrap">
				{#if mine}
					{#if tab === 'profiles'}
						<button
							type="button"
							class="ln-btn primary small"
							disabled={locked}
							onclick={() => {
								edit = null;
								mode = 'draft';
							}}><Glyph name="plus" size={16} />{tr('Новая сборка', 'New profile')}</button
						>
					{:else}
						<button
							type="button"
							class="ln-btn primary small"
							disabled={locked}
							onclick={() => (mode = 'upload')}
							><Glyph name="plus" size={16} />{tr('Добавить ZIP', 'Add ZIPs')}</button
						>
					{/if}
				{:else if !saved && tab === 'profiles'}
					<button
						type="button"
						class="ln-btn small"
						disabled={locked || !rows.length}
						onclick={() => (mode = 'lookup')}
						><Glyph name="hash" size={16} />{tr('По UUID', 'By UUID')}</button
					>
				{/if}
				<button
					type="button"
					class="ln-icon"
					disabled={locked}
					title={tr('Обновить', 'Refresh')}
					aria-label={tr('Обновить', 'Refresh')}
					onclick={updateList}><Glyph name="refresh" /></button
				>
			</div>
		</div>
		{#if mine}
			<div class="ln-row ln-between ln-small ln-muted">
				<span class="ln-row ln-word"
					><Glyph name={active?.visible ? 'visibility' : 'off'} size={16} />
					{active?.visible
						? tr('Видно группе', 'Visible to') + ' «' + active.name + '»'
						: tr('Видно только вам', 'Private to you')}
				</span>
				<a class="ln-link" href="/lan?view=groups">{tr('Настроить', 'Settings')}</a>
			</div>
		{/if}
		{#if (tab === 'profiles' ? rows.length : packages.length) > 6}
			<input
				type="search"
				aria-label={tr('Поиск', 'Search')}
				placeholder={tr('Поиск по названию…', 'Search by name…')}
				bind:value={filter}
			/>
		{/if}
		{#if busy && !mode}<p class="ln-tip ln-progress" role="status">{busy}</p>{/if}
		{#if error && !mode}<div class="ln-error" role="alert">{error}</div>{/if}
		<div class="ln-scroll ln-column">
			{#if tab === 'profiles'}
				{#each shown as r (r.repositoryUuid + '/' + r.summary.profileUuid)}
					{@const m = r.summary}
					{@const available = r.cached && m.revision > r.cached.revision}
					{#if openProfile && openProfile.repositoryUuid === r.repositoryUuid && openProfile.profileUuid === m.profileUuid}
						{@const doc = openProfile}
						{#key keyFor(doc) + '/' + doc.revision + '/' + (current?.revision ?? 0)}
							<ProfileCard
								profile={doc}
								prior={current}
								plan={preview}
								{mine}
								host={ownerName ?? tr('Сохранено', 'Saved')}
								collapse={reset}
								edit={() => {
									edit = doc;
									mode = 'draft';
								}}
								pull={() => (mode = 'download')}
								install={beginInstall}
								remove={confirmRemoval}
								{unavailable}
								installed={imports[keyFor(doc) + '/' + (current?.revision ?? doc.revision)]}
								busy={locked}
								inspect={showVersion}
							/>
						{/key}
					{:else}
						<button
							type="button"
							class="ln-pack ln-row"
							aria-expanded="false"
							disabled={locked}
							onclick={() =>
								run(tr('Проверка состава…', 'Checking profile…'), () => readProfile(r))}
						>
							<span class="ln-avatar"><Glyph name="box" size={24} /></span>
							<span class="ln-grow"
								><strong class="ln-title">{m.name}</strong>
								<span class="ln-short-id">{m.profileUuid.slice(0, 8)}</span>
								<small
									>{saved
										? (r.member?.name ?? tr('Владелец недоступен', 'Owner unavailable')) + ' · '
										: ''}{modCount(m.modCount)}{!saved && r.cached
										? ' · ' + tr('В подписках', 'Subscribed')
										: ''}</small
								>
							</span>
							<span class="ln-version" class:new={!!available}>
								{#if available && r.cached}{version(r.cached.revision)}
									<Glyph name="arrow" size={15} />{m.revision}
								{:else}{version(m.revision)}{/if}
							</span><Glyph name="chevron" />
						</button>
					{/if}
				{:else}
					{#if !locked && !error}
						<div class="ln-welcome">
							<span class="ln-glyph"><Glyph name={saved ? 'subscribed' : 'box'} size={28} /></span>
							{#if filter}<h3>{tr('Совпадений нет', 'No matches')}</h3>
							{:else if saved}
								<h3>{tr('Нет загруженных сборок', 'No downloaded profiles')}</h3>
								<p>
									{tr(
										'Выберите компьютер друга и скачайте сборку. Она останется здесь даже без подключения.',
										'Choose a friend and download a profile. It will remain available here offline.'
									)}
								</p>
							{:else if mine}
								<h3>{tr('Подготовьте первую сборку', 'Prepare your first profile')}</h3>
								<p>
									{tr(
										'Соберите её из профиля Gale и исходных ZIP. Друзья получат доступ, когда вы включите видимость в настройках группы.',
										'Use a Gale profile and original ZIPs. Your friends can access the catalog when you enable visibility in group settings.'
									)}
								</p>
								<button type="button" class="ln-btn" onclick={() => (mode = 'upload')}
									><Glyph name="upload" />{tr('Добавить ZIP модов', 'Add mod ZIPs')}</button
								>
							{:else}<h3>{tr('Нет сборок для этой игры', 'No profiles for this game')}</h3>{/if}
						</div>
					{/if}
				{/each}
			{:else}
				{#each files as pkg (pkg.versionUuid)}
					<button
						class="ln-pack ln-row"
						type="button"
						disabled={locked}
						onclick={() => {
							selectedPackage = pkg;
							cachedPath = '';
							mode = 'zip';
						}}
					>
						<span class="ln-avatar"><Glyph name="file" size={22} /></span>
						<span class="ln-grow"
							><strong>{pkg.name}</strong><small
								>{pkg.version} · {bytes(pkg.fileSize)} · {pkg.sha256.slice(0, 10)}</small
							></span
						>
						<span class="ln-secondary ln-small"
							>{mine ? tr('Сведения', 'Details') : tr('Скачать', 'Download')}</span
						>
						<Glyph name={mine ? 'info' : 'download'} />
					</button>
				{:else}
					{#if !locked}<div class="ln-welcome">
							<span class="ln-glyph"><Glyph name="file" size={28} /></span>
							<h3>{tr('Нет подходящих ZIP', 'No matching ZIPs')}</h3>
							{#if mine}<p>
									{tr(
										'В корне каждого архива нужен manifest.json. Выберите сразу несколько файлов или добавляйте их по одному.',
										'Each archive needs a root manifest.json. You can select one or several files.'
									)}
								</p>{/if}
						</div>{/if}
				{/each}
			{/if}
		</div>
	{/if}
</section>

{#if mode === 'draft'}
	<Publish {game} editing={edit} {close} done={afterPublish} />
{:else if mode}
	<Modal {title} {close} busy={locked}>
		{#if mode === 'lookup'}
			<p class="ln-muted">
				{tr('Поиск только на выбранном компьютере', 'Only this computer will be searched')} · {member?.name}
			</p>
			<form
				class="ln-column"
				onsubmit={(e) => {
					e.preventDefault();
					lookup();
				}}
			>
				<label class="ln-field"
					>{tr('UUID сборки', 'Profile UUID')}<input
						data-first
						bind:value={target}
						required
						spellcheck="false"
						maxlength="40"
					/></label
				>
				<div class="ln-end">
					<button type="submit" class="ln-btn primary" disabled={!target.trim() || locked}
						><Glyph name="search" />{tr('Открыть сборку', 'Open profile')}</button
					>
				</div>
			</form>
		{:else if mode === 'upload'}
			<p>
				{tr(
					'Выберите один или несколько исходных ZIP с manifest.json. Пакеты попадут в каталог игры',
					'Choose original ZIPs containing manifest.json. Packages will appear under'
				)} <b>{games.active?.name}</b>.
			</p>
			<p class="ln-tip">
				{tr(
					'Изменённый архив получит новый UUID выпуска, даже если номер версии остался прежним.',
					'A rebuilt archive gets a new release UUID even if the version number is unchanged.'
				)}
			</p>
			{#if active?.visible}<p class="ln-caution">
					{tr(
						'Группа сразу увидит добавленные моды.',
						'Members can access these mods immediately.'
					)}
				</p>{/if}
			<div class="ln-end">
				<button type="button" class="ln-btn" disabled={locked} onclick={close}
					>{tr('Отмена', 'Cancel')}</button
				>
				<button type="button" class="ln-btn primary" disabled={locked} onclick={addZips}
					><Glyph name="upload" />{tr('Выбрать ZIP', 'Choose ZIPs')}</button
				>
			</div>
		{:else if mode === 'zip' && selectedPackage}
			{@const pkg = selectedPackage}
			<div class="ln-row">
				<span class="ln-avatar"><Glyph name="file" size={24} /></span>
				<div class="ln-grow">
					<strong>{pkg.name}</strong><small
						>{pkg.version} · {bytes(pkg.fileSize)} · {mine
							? tr('Мой ПК', 'My PC')
							: member?.name}</small
					>
				</div>
			</div>
			{#each [[tr('UUID мода', 'Package UUID'), pkg.packageUuid], [tr('UUID выпуска', 'Release UUID'), pkg.versionUuid], ['SHA-256', pkg.sha256]] as pair}
				<div class="ln-field">
					{pair[0]}
					<div class="ln-row">
						<code class="ln-code ln-grow">{pair[1]}</code><button
							class="ln-icon"
							type="button"
							aria-label={tr('Копировать ', 'Copy ') + pair[0]}
							onclick={() => copy(pair[1])}><Glyph name="copy" /></button
						>
					</div>
				</div>
			{/each}
			{#if cachedPath}
				<p class="ln-callout">
					{tr('ZIP проверен. Установка в профиль', 'ZIP verified. Installation in')} «{profiles
						.active?.name}» {tr(
						'заменит одноимённый локальный мод и включит его. Устанавливайте только доверенные моды.',
						'will replace a local mod of the same name and enable it. Install only trusted mods.'
					)}
				</p>
				<div class="ln-row ln-small">
					<code class="ln-grow">{cachedPath}</code><button
						type="button"
						class="ln-icon"
						aria-label={tr('Копировать путь', 'Copy path')}
						onclick={() => copy(cachedPath)}><Glyph name="copy" /></button
					>
				</div>
			{/if}
			<div class="ln-end">
				<button type="button" class="ln-btn" disabled={locked} onclick={close}
					>{tr('Закрыть', 'Close')}</button
				>
				{#if !mine}
					<button
						type="button"
						class="ln-btn primary"
						disabled={locked ||
							!remote ||
							(!!cachedPath && (profiles.activeInstallAndConfigLocked || !profiles.active))}
						onclick={single}
					>
						<Glyph name={cachedPath ? 'box' : 'download'} />{cachedPath
							? tr('Установить в профиль', 'Install into profile')
							: tr('Скачать ZIP', 'Download ZIP')}
					</button>
				{/if}
			</div>
		{:else if mode === 'download' && preview}
			<div class="ln-row">
				<span class="ln-avatar"><Glyph name="box" /></span><span class="ln-grow"
					><strong>{preview.manifest.name} · {version(preview.manifest.revision)}</strong><small
						>{ownerName} · {modCount(preview.manifest.mods.length)}</small
					></span
				>
			</div>
			<div class="ln-frame ln-space">
				<div class="ln-row ln-between">
					<b>{tr('К загрузке по LAN', 'LAN download')}</b><span>{bytes(preview.downloadBytes)}</span
					>
				</div>
				{#if preview.manifest.configs?.length}
					<div class="ln-row ln-between ln-small">
						<span
							>{tr('Конфиги к загрузке', 'Config files to download')} · {preview.configDownloads
								.length}</span
						>
						<span>{bytes(preview.configDownloads.reduce((n, f) => n + f.fileSize, 0))}</span>
					</div>
				{/if}
				<div class="ln-review-list">
					{#each preview.downloads as pkg}
						<div class="ln-row ln-between ln-small">
							<span class="ln-grow">{pkg.name} · {pkg.version}</span>{bytes(pkg.fileSize)}
						</div>
					{:else}<p class="ln-muted">
							{tr('Дополнительные ZIP не нужны.', 'No additional ZIP files needed.')}
						</p>{/each}
				</div>
			</div>
			<p class="ln-tip">
				{tr(
					'Сборка попадёт в подписки. При установке копии недостающие публичные моды загрузятся с Thunderstore.',
					'The snapshot will be saved in subscriptions. Installing a copy downloads any missing public mods from Thunderstore.'
				)}
			</p>
			<div class="ln-end">
				<button class="ln-btn" type="button" disabled={locked} onclick={close}
					>{tr('Отмена', 'Cancel')}</button
				>
				<button class="ln-btn primary" type="button" disabled={locked} onclick={pull}
					><Glyph name="download" />{preview.downloadBytes
						? tr('Скачать', 'Download')
						: tr('Сохранить', 'Save')}</button
				>
			</div>
		{:else if mode === 'remove' && removal}
			<div class="ln-frame ln-space">
				<strong class="ln-word">{removal.name} · {version(removal.revision)}</strong>
				<span class="ln-muted ln-small"
					>{modCount(removal.mods.length)} · {ownerName ??
						tr('Владелец недоступен', 'Owner unavailable')}</span
				>
				<code class="ln-word">{removal.profileUuid}</code>
			</div>
			{#if mine}
				<p class="ln-caution">
					{tr(
						'Из вашего репозитория будут удалены все версии этой сборки. Восстановить публикацию с тем же UUID нельзя.',
						'This removes all versions of this publication from your repository. You cannot restore the publication with the same UUID.'
					)}
				</p>
				<p class="ln-tip">
					{tr(
						'Отдельные моды, установленные профили и уже скачанные друзьями копии сохранятся.',
						'Published mods, installed profiles and copies already downloaded by friends will remain.'
					)}
				</p>
			{:else}
				<p>
					{tr(
						'Сборка исчезнет из подписок. Вы перестанете получать сведения об обновлениях. Созданные профили и файлы в кэше сохранятся.',
						'This removes the subscription and stops update notices. Existing profiles and cached files will remain.'
					)}
				</p>
				<p class="ln-tip">
					{tr(
						'Для повторной подписки нужен доступ к публикации владельца.',
						'To subscribe again you will need access to the owner’s publication.'
					)}
				</p>
			{/if}
			<div class="ln-end">
				<button type="button" class="ln-btn" disabled={locked} onclick={close}
					>{tr('Отмена', 'Cancel')}</button
				>
				<button type="button" class="ln-btn danger" disabled={locked} onclick={removeProfile}
					>{mine
						? tr('Удалить сборку', 'Delete publication')
						: tr('Отписаться', 'Unsubscribe')}</button
				>
			</div>
		{:else if mode === 'install' && buildTarget}
			<div class="ln-frame ln-space">
				<strong>{buildTarget.name} · {version(buildTarget.revision)}</strong>
				<span class="ln-muted"
					>{modCount(buildTarget.mods.length)} · {buildTarget.mods.filter((m) => m.source === 'LAN')
						.length} LAN</span
				>
			</div>
			<DependencyNotice input={buildTarget} busy={locked} />
			<InstallConfigs profile={buildTarget} bind:selection={installConfigs} busy={locked} />
			<form
				class="ln-column"
				onsubmit={(e) => {
					e.preventDefault();
					install();
				}}
			>
				<label class="ln-field"
					>{tr('Имя нового профиля', 'New profile name')}<input
						data-first
						maxlength="70"
						required
						bind:value={name}
					/></label
				>
				<p class="ln-tip">
					{tr(
						'Активный профиль сохранится. Для публичных модов нужен актуальный каталог Thunderstore.',
						'Your current profile stays active. Public mods require an up-to-date Thunderstore catalog.'
					)}
				</p>
				<div class="ln-caution">
					{tr(
						'Моды могут выполнять код. Убедитесь, что доверяете владельцу сборки.',
						'Mods can execute code. Only install a profile from a trusted source.'
					)}
				</div>
				<div class="ln-end">
					<button type="button" class="ln-btn" disabled={locked} onclick={close}
						>{tr('Позже', 'Later')}</button
					>
					<button type="submit" class="ln-btn primary" disabled={locked || !name.trim()}
						><Glyph name="box" />{tr(
							'Собрать профиль из сборки',
							'Create profile from collection'
						)}</button
					>
				</div>
			</form>
		{:else if mode === 'installed'}
			<p class="ln-callout ln-word">{name} · {tr('Готово', 'Ready')}</p>
			<div class="ln-end">
				<button type="button" class="ln-btn" onclick={close}>{tr('Остаться', 'Stay here')}</button>
				<button type="button" class="ln-btn primary" disabled={locked} onclick={goToCopy}
					>{tr('Открыть профиль', 'Open profile')}</button
				>
			</div>
		{:else if mode === 'history' && history}
			<h3>{history.name} · {version(history.revision)}</h3>
			{#if history.configs?.length}
				<details class="ln-manual">
					<summary>{tr('Конфиги', 'Config files')} · {history.configs.length}</summary>
					<div class="ln-review-list">
						{#each history.configs as file}
							<div class="ln-row ln-small">
								<span class="ln-grow">{file.path}</span>{bytes(file.fileSize)}
							</div>
						{/each}
					</div>
				</details>
			{/if}
			<div class="ln-review-list">
				{#each history.mods as item}
					<div class="ln-mod">
						<span class="ln-grow" class:ln-off={!item.enabled}
							>{item.source === 'LAN'
								? item.package.name + ' ' + item.package.version
								: item.fullName}</span
						><small>{item.source}</small>
					</div>
				{/each}
			</div>
			<div class="ln-end">
				<button
					type="button"
					class="ln-btn primary"
					disabled={locked}
					onclick={() => history && beginInstall(history)}
				>
					<Glyph name="box" size={16} />{tr(
						'Собрать профиль из сборки',
						'Create profile from collection'
					)}
				</button>
			</div>
		{/if}
		{#if busy}<p class="ln-progress" role="status">{busy}</p>{/if}
		{#if error}<div class="ln-error" role="alert">{error}</div>{/if}
	</Modal>
{/if}
