<script lang="ts">
	import { onMount, type Snippet } from 'svelte';
	import Glyph from './Glyph.svelte';
	import { tr } from './ui';

	let {
		title,
		close,
		children,
		wide = false,
		busy = false
	}: {
		title: string;
		close: () => void;
		children: Snippet;
		wide?: boolean;
		busy?: boolean;
	} = $props();
	let dialog: HTMLDialogElement;

	onMount(() => {
		dialog.showModal();
		const field = dialog.querySelector<HTMLInputElement>('[data-first]');
		if (field) {
			field.focus();
			field.select();
		}
		return () => dialog.close();
	});
</script>

<dialog
	bind:this={dialog}
	class="gln ln-modal"
	class:wide
	aria-label={title}
	oncancel={(event) => {
		event.preventDefault();
		if (!busy) close();
	}}
>
	<header class="ln-row ln-between">
		<h2>{title}</h2>
		<button
			class="ln-icon"
			type="button"
			disabled={busy}
			aria-label={tr('Закрыть', 'Close')}
			onclick={close}><Glyph name="close" size={22} /></button
		>
	</header>
	{@render children()}
</dialog>
