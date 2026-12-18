<script lang="ts">
	import { onMount } from 'svelte';
	import { wsUrl } from '#lib/api/ws.ts';

	let { id }: { id: string } = $props();
	let screen = $state<HTMLDivElement>();
	let status = $state<'connecting' | 'open' | 'closed'>('connecting');
	let clean = $state(true);
	let rfb: import('@novnc/novnc').default | undefined;

	async function connect() {
		if (!screen) return;
		rfb?.disconnect();
		status = 'connecting';
		const { default: RFB } = await import('@novnc/novnc');
		const r = new RFB(screen, wsUrl(`/api/instances/${id}/console/vnc`), {
			shared: true,
			wsProtocols: ['binary']
		});
		r.scaleViewport = true;
		r.resizeSession = false;
		r.addEventListener('connect', () => {
			status = 'open';
			r.focus();
		});
		r.addEventListener('disconnect', (e) => {
			if (rfb !== r) return;
			status = 'closed';
			clean = (e as CustomEvent<{ clean: boolean }>).detail?.clean ?? false;
		});
		rfb = r;
	}

	onMount(() => {
		connect();
		return () => {
			const r = rfb;
			rfb = undefined;
			r?.disconnect();
		};
	});
</script>

<div class="flex flex-col gap-2">
	<div class="flex flex-wrap items-center gap-2 text-sm">
		<span role="status">
			{status === 'open' ? 'Conectada' : status === 'connecting' ? 'Conectando…' : 'Desconectada'}
		</span>
		<button type="button" class="btn" disabled={status !== 'open'} onclick={() => rfb?.sendCtrlAltDel()}>Ctrl+Alt+Supr</button>
		<button type="button" class="btn" onclick={() => screen?.requestFullscreen()}>Pantalla completa</button>
		<button type="button" class="btn" onclick={connect}>Reconectar</button>
	</div>
	{#if status === 'closed'}
		<p class="text-sm text-amber-900" role="alert">
			{clean ? 'La consola gráfica se cerró.' : 'No se pudo abrir la consola gráfica.'} ¿La VM está parada?
		</p>
	{/if}
	<div bind:this={screen} class="h-[28rem] overflow-hidden rounded bg-black" aria-label="Pantalla de la VM"></div>
</div>
