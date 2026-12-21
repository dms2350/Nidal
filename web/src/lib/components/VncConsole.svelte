<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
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
			{status === 'open' ? t('con.open') : status === 'connecting' ? t('con.connecting') : t('con.closed')}
		</span>
		<button type="button" class="btn" disabled={status !== 'open'} onclick={() => rfb?.sendCtrlAltDel()}>{t('con.cad')}</button>
		<button type="button" class="btn" onclick={() => screen?.requestFullscreen()}>{t('con.fullscreen')}</button>
		<button type="button" class="btn" onclick={connect}>{t('con.reconnect')}</button>
	</div>
	{#if status === 'closed'}
		<p class="text-sm text-amber-900" role="alert">
			{clean ? t('con.vncClosed') : t('con.vncFailed')} {t('con.isStopped')}
		</p>
	{/if}
	<div bind:this={screen} class="h-[28rem] overflow-hidden rounded bg-black" aria-label={t('con.screen')}></div>
</div>
