<script lang="ts">
	import { onMount } from 'svelte';
	import { wsUrl } from '#lib/api/ws.ts';

	let { id }: { id: string } = $props();
	let host = $state<HTMLDivElement>();
	let status = $state<'connecting' | 'open' | 'closed'>('connecting');
	let ws: WebSocket | undefined;
	let term: import('@xterm/xterm').Terminal | undefined;

	function connect() {
		ws?.close();
		status = 'connecting';
		const socket = new WebSocket(wsUrl(`/api/instances/${id}/console/serial`), ['binary']);
		socket.binaryType = 'arraybuffer';
		socket.onopen = () => {
			status = 'open';
			term?.focus();
		};
		socket.onmessage = (e) => term?.write(new Uint8Array(e.data as ArrayBuffer));
		// El navegador no expone el código HTTP de una actualización rechazada.
		socket.onclose = () => {
			if (ws === socket) status = 'closed';
		};
		ws = socket;
	}

	onMount(() => {
		let disposed = false;
		let observer: ResizeObserver | undefined;
		(async () => {
			// Carga diferida: xterm solo pesa en esta página.
			const [{ Terminal }, { FitAddon }] = await Promise.all([
				import('@xterm/xterm'),
				import('@xterm/addon-fit'),
				import('@xterm/xterm/css/xterm.css')
			]);
			if (disposed || !host) return;
			term = new Terminal({ cursorBlink: true, fontSize: 14, convertEol: false });
			const fit = new FitAddon();
			term.loadAddon(fit);
			term.open(host);
			fit.fit();
			term.onData((d) => {
				if (ws?.readyState === WebSocket.OPEN) ws.send(new TextEncoder().encode(d));
			});
			observer = new ResizeObserver(() => fit.fit());
			observer.observe(host);
			connect();
		})();
		return () => {
			disposed = true;
			observer?.disconnect();
			const s = ws;
			ws = undefined;
			s?.close();
			term?.dispose();
		};
	});
</script>

<div class="flex flex-col gap-2">
	<div class="flex items-center gap-3 text-sm">
		<span role="status">
			{status === 'open' ? 'Conectada' : status === 'connecting' ? 'Conectando…' : 'Desconectada'}
		</span>
		<button type="button" class="btn" onclick={connect}>Reconectar</button>
	</div>
	{#if status === 'closed'}
		<p class="text-sm text-amber-900" role="alert">
			No se pudo abrir o se cerró la consola serie. ¿La VM está parada u otra consola serie está abierta?
		</p>
	{/if}
	<div bind:this={host} class="min-h-72 rounded bg-black p-1" aria-label="Terminal de la consola serie"></div>
</div>
