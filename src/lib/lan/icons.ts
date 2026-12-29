// Stock Gale normally loads icons from the Internet. Keep its controls available
// on an isolated LAN. Upstream attribution is in static/lan-icons-license.txt.
import { addCollection, addIcon } from '@iconify/svelte';
import { icons } from './Glyph.svelte';
import mdi from './mdi.json';
import ph from './ph.json';

addCollection(mdi);
addCollection(ph);
addIcon('gale:lan', {
	width: 24,
	height: 24,
	body:
		'<path fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" d="' +
		icons.network +
		'"/>'
});
