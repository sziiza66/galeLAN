<script lang="ts">
	import type { Binding } from '$lib/api/lan';
	import { network } from './session.svelte';
	import Glyph from './Glyph.svelte';
	import { tr } from './ui';

	let { binding = $bindable(), disabled = false }: { binding: Binding; disabled?: boolean } =
		$props();
	const selected = $derived(
		network.adapters.find(
			(a) => a.ip === binding.ip && (!binding.adapter || a.adapter === binding.adapter)
		) ?? network.adapters.find((a) => a.adapter === binding.adapter && !!binding.adapter)
	);
	function choose(ip: string) {
		const adapter = network.adapters.find((a) => a.ip === ip);
		if (adapter) binding = { ...binding, adapter: adapter.adapter, ip: adapter.ip };
	}
</script>

<div class="ln-network">
	<label class="ln-field">
		{tr('Сетевой адаптер', 'Network adapter')}
		<select value={selected?.ip ?? ''} onchange={(e) => choose(e.currentTarget.value)} {disabled}>
			{#if !selected}<option value="" disabled>{tr('Выберите адаптер', 'Choose adapter')}</option
				>{/if}
			{#each network.adapters as a}
				<option value={a.ip}
					>{a.ip === '127.0.0.1' ? tr('Только этот компьютер', 'This computer only') : a.name} · {a.ip}</option
				>
			{/each}
		</select>
	</label>
	<label class="ln-field">
		{tr('Порт', 'Port')}
		<input
			type="number"
			min="1024"
			max="65535"
			step="1"
			required
			bind:value={binding.port}
			{disabled}
		/>
	</label>
	{#if !disabled}
		<button
			class="ln-icon"
			type="button"
			title={tr('Обновить список', 'Refresh adapters')}
			aria-label={tr('Обновить список', 'Refresh adapters')}
			onclick={() => network.interfaces()}><Glyph name="refresh" /></button
		>
	{/if}
</div>
{#if binding.ip === '127.0.0.1'}<p class="ln-muted ln-small">
		{tr(
			'Доступ только на этом ПК. Для друзей выберите LAN или Radmin VPN.',
			'Local testing only. Choose a LAN or Radmin VPN adapter for friends.'
		)}
	</p>{/if}
