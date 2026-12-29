<script lang="ts" module>
	export const icons = {
		network: 'M8 3h8v6H8z M2 16h7v5H2z M15 16h7v5h-7z M12 9v3M5.5 16v-4h13v4',
		group:
			'M14 21v-2a5 5 0 0 0-5-5H7a5 5 0 0 0-5 5v2 M12 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0 M16 4a3.5 3.5 0 0 1 0 7 M17 14a5 5 0 0 1 5 5v2',
		pc: 'M2 4h20v13H2z M8 21h8M12 17v4',
		storage: 'M3 13 6 4h12l3 9 M2 13h20v7H2z M6 16.5h.2M10 16.5h.2',
		subscribed: 'M5 21V3h14v18l-7-4z M9 10l2 2 4-4',
		trash: 'M3 6h18 M9 6V3h6v3 M5 6l1 15h12l1-15 M10 10v7m4-7v7',
		plus: 'M4 12h16M12 4v16',
		close: 'M5 5l14 14m0-14L5 19',
		chevron: 'M6 9l6 6 6-6',
		up: 'M6 15l6-6 6 6',
		right: 'm9 6 6 6-6 6',
		arrow: 'M3 12h17m-6-6 6 6-6 6',
		check: 'M4 12l5 5L20 6',
		file: 'M5 2h9l5 5v15H5z M14 2v6h5 M9 13h6m-6 4h4',
		gear: 'M10 2h4l.7 2.7 2 .9 2.7-1.1L22 9l-2.2 1.8v2.4L22 15l-2.6 4.5-2.7-1.1-2 .9L14 22h-4l-.7-2.7-2-.9-2.7 1.1L2 15l2.2-1.8v-2.4L2 9l2.6-4.5 2.7 1.1 2-.9Z M15.2 12a3.2 3.2 0 1 1-6.4 0 3.2 3.2 0 0 1 6.4 0',
		lock: 'M5 10h14v11H5zM8 10V7a4 4 0 0 1 8 0v3M12 14v3',
		shield: 'M12 2 20 5v6q0 7-8 11-8-4-8-11V5z M8 12l3 3 5-6',
		hash: 'M9 3 6 21M18 3l-3 18M4 8h17M3 16h17',
		refresh: 'M20 5v5h-5m5 0A8 8 0 1 0 19 17',
		upload: 'M4 15v5h16v-5M12 16V3L7 8m5-5 5 5',
		download: 'M4 15v5h16v-5M12 3v12l-5-5m5 5 5-5',
		box: 'M12 2 3 7v10l9 5 9-5V7z M3 7l9 5 9-5m-9 5v10M8 5l8 5v4',
		cloud: 'M6 19a4.5 4.5 0 0 1-.6-9A7 7 0 0 1 19 9a5 5 0 0 1-.7 10Z',
		thunder: 'M14 2 4 14h7l-1 8 10-12h-7z',
		search: 'M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0ZM16 16l5 5',
		copy: 'M8 8h13v13H8zM15 5V3H3v12h2',
		edit: 'M3 21l5-1 13-13-4-4L4 16ZM14 6l4 4',
		visibility: 'M2 12q10-15 20 0-10 15-20 0 M15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0',
		off: 'M3 3l18 18M8 6q8-4 14 6l-3 4m-3 2Q8 22 2 12l3-4',
		remove: 'M4 7h16M6 7l1 14h10l1-14M9 7V3h6v4M10 11v6m4-6v6',
		link: 'm9 15 6-6m-3 8-2 2a5 5 0 1 1-7-7l3-3m6-2 2-2a5 5 0 1 1 7 7l-3 3',
		radio:
			'M14 12a2 2 0 1 1-4 0 2 2 0 0 1 4 0M8 8a6 6 0 0 0 0 8m8 0a6 6 0 0 0 0-8M5 5a10 10 0 0 0 0 14m14 0a10 10 0 0 0 0-14',
		pause: 'M8 5v14m8-14v14',
		info: 'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M12 11v6m0-10h.01',
		send: 'm3 4 19 8-19 8 3-8Zm3 8h15',
		exit: 'M10 4H4v16h6M9 12h12m-5-5 5 5-5 5'
	};
</script>

<script lang="ts">
	let { name, size = 18 }: { name: keyof typeof icons; size?: number } = $props();
</script>

<svg
	width={size}
	height={size}
	viewBox="0 0 24 24"
	fill="none"
	stroke="currentColor"
	stroke-width="1.85"
	stroke-linecap="round"
	stroke-linejoin="round"
	aria-hidden="true"
	style="flex:none"
>
	<path d={icons[name]} />
</svg>
