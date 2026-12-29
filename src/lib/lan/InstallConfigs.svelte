<script lang="ts">
	import * as net from '$lib/api/lan';
	import profiles from '$lib/state/profile.svelte';
	import { tr, readable } from './ui';
	import Modal from './Modal.svelte';
	import ConfigTree from './ConfigTree.svelte';
	import Glyph from './Glyph.svelte';

	let {
		profile,
		selection = $bindable(),
		busy
	}: {
		profile: net.Manifest;
		selection: net.ConfigInstall | null;
		busy: boolean;
	} = $props();
	const configs = $derived(profile.configs ?? []);
	const available = $derived(profiles.list.filter((p) => !p.missing));
	const preserved = $derived(available.find((p) => p.id === selection?.previousProfileId));
	const count = $derived(selection?.paths.length ?? configs.length);
	let shown = $state(false);
	let items = $state.raw<net.ConfigChoice[]>([]);
	let localId = $state<number | null>(null);
	let loading = $state(false);
	let error = $state('');
	const selected = $derived(items.filter((c) => c.included).map((c) => c.file.path));
	function open() {
		localId = selection?.previousProfileId ?? null;
		const checked = selection ? new Set(selection.paths) : null;
		items = configs.map((file) => ({ file, included: checked?.has(file.path) ?? true }));
		error = '';
		shown = true;
	}
	async function choose(id: string) {
		const value = id ? Number(id) : null;
		error = '';
		loading = true;
		try {
			const mine =
				value === null
					? []
					: (await net.configFiles(profile.game, { type: 'local', profileId: value })).files;
			const local = new Set(mine.map((c) => c.file.path.toLowerCase()));
			items = configs.map((file) => ({ file, included: !local.has(file.path.toLowerCase()) }));
			localId = value;
		} catch (e) {
			error = readable(e);
			localId = null;
			items = configs.map((file) => ({ file, included: true }));
		} finally {
			loading = false;
		}
	}
	function save() {
		selection = { previousProfileId: localId, paths: selected };
		shown = false;
	}
</script>

{#if configs.length || available.length}
	<div class="ln-frame ln-row ln-between ln-wrap">
		<div class="ln-grow">
			<b>{tr('Конфиги сборки', 'Profile configs')} · {count} / {configs.length}</b>
			{#if preserved}<small>{tr('Мои настройки из', 'My settings from')} «{preserved.name}»</small>
			{:else if !count}<small>{tr('Настройки по умолчанию', 'Default settings')}</small>{/if}
		</div>
		<button type="button" class="ln-link" disabled={busy} onclick={open}
			><Glyph name="gear" size={16} />{tr('Настроить', 'Configure')}</button
		>
	</div>
{/if}

{#if shown}
	<Modal
		title={tr('Настройки новой копии', 'Settings for the new copy')}
		wide
		close={() => (shown = false)}
		busy={loading}
	>
		{#if available.length}
			<label class="ln-field"
				>{tr('Перенести мои настройки из профиля', 'Copy my settings from a profile')}
				<select
					value={localId === null ? '' : String(localId)}
					disabled={loading}
					onchange={(e) => choose(e.currentTarget.value)}
				>
					<option value="">{tr('Не переносить', 'Do not copy')}</option>
					{#each available as p}<option value={String(p.id)}>{p.name}</option>{/each}
				</select>
			</label>
		{/if}
		{#if loading}<p class="ln-tip">{tr('Сравнение настроек…', 'Comparing settings…')}</p>
		{:else}
			{#if localId !== null}
				<p class="ln-tip">
					{tr(
						'Свои настройки сохранятся в новой копии. Отметьте файлы автора, которыми хотите заменить свои. Исходный профиль останется без изменений.',
						'Your settings carry over to the new copy. Check any files from the author that should replace yours. The original profile stays unchanged.'
					)}
				</p>
			{:else if configs.length}
				<p class="ln-tip">
					{tr(
						'Выберите файлы автора для новой копии. Снимите все галочки, чтобы оставить настройки модов по умолчанию.',
						'Choose files from the author. Uncheck all to use the mods’ default settings.'
					)}
				</p>
			{/if}
			{#if items.length}
				<ConfigTree {items} change={(v) => (items = v)} />
			{:else}<p class="ln-tip">
					{tr('В сборке нет конфигов автора.', 'The author did not include config files.')}
				</p>{/if}
		{/if}
		{#if error}<div class="ln-error" role="alert">{error}</div>{/if}
		<div class="ln-end">
			<button type="button" class="ln-btn" disabled={loading} onclick={() => (shown = false)}
				>{tr('Отмена', 'Cancel')}</button
			>
			<button type="button" class="ln-btn primary" disabled={loading} onclick={save}
				>{tr('Применить', 'Apply')}</button
			>
		</div>
	</Modal>
{/if}
