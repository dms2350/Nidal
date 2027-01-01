<script lang="ts">
	import Actions from '#lib/components/Actions.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { onMount } from 'svelte';
	import { wsUrl } from '#lib/api/ws.ts';
	import { COMBOS, press, stroke, typeKeys } from '#lib/keys.ts';

	let { id, tall = false }: { id: string; tall?: boolean } = $props();
	let screen = $state<HTMLDivElement>();
	let status = $state<'connecting' | 'open' | 'closed'>('connecting');
	let clean = $state(true);
	let rfb: import('@novnc/novnc').default | undefined;
	let viewOnly = $state(false);
	let text = $state('');
	let typing = $state(false);
	let missing = $derived(typeKeys(text).missing);
	/** Tras un reinicio la pantalla vuelve sola: se reintenta durante un minuto. */
	let retry: ReturnType<typeof setTimeout> | undefined;
	let retries = 0;

	const send = (keysym: number, code: string, down: boolean) => rfb?.sendKey(keysym, code, down);

	async function write(e: SubmitEvent) {
		e.preventDefault();
		typing = true;
		for (const k of typeKeys(text).keys) {
			if (status !== 'open') break;
			stroke(send, k);
			// El teclado virtual tiene una cola corta: de golpe se perderían teclas.
			await new Promise((r) => setTimeout(r, 25));
		}
		typing = false;
		// Puede ser una contraseña: no se queda a la vista.
		text = '';
		rfb?.focus();
	}

	async function connect() {
		if (!screen) return;
		clearTimeout(retry);
		// Sin dueño antes de cerrarla: su aviso de desconexión no debe programar otro reintento.
		const old = rfb;
		rfb = undefined;
		old?.disconnect();
		status = 'connecting';
		const { default: RFB } = await import('@novnc/novnc');
		const r = new RFB(screen, wsUrl(`/api/instances/${id}/console/vnc`), {
			shared: true,
			wsProtocols: ['binary']
		});
		r.scaleViewport = true;
		r.resizeSession = false;
		r.viewOnly = viewOnly;
		r.addEventListener('connect', () => {
			status = 'open';
			retries = 0;
			r.focus();
		});
		r.addEventListener('disconnect', (e) => {
			if (rfb !== r) return;
			status = 'closed';
			clean = (e as CustomEvent<{ clean: boolean }>).detail?.clean ?? false;
			if (retries++ < 12) retry = setTimeout(connect, 5000);
		});
		rfb = r;
	}

	onMount(() => {
		connect();
		return () => {
			clearTimeout(retry);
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
		<button type="button" class="btn" disabled={status !== 'open' || viewOnly} onclick={() => rfb?.sendCtrlAltDel()}>{t('con.cad')}</button>
		<select
			class="input w-auto"
			aria-label={t('con.keys')}
			disabled={status !== 'open' || viewOnly}
			value=""
			onchange={(e) => {
				press(send, COMBOS[e.currentTarget.value]);
				e.currentTarget.value = '';
				rfb?.focus();
			}}
		>
			<option value="" disabled>{t('con.keys')}</option>
			{#each Object.keys(COMBOS) as name (name)}<option value={name}>{name}</option>{/each}
		</select>
		<Actions
			items={[
				{ icon: 'expand', label: t('con.fullscreen'), run: () => screen?.requestFullscreen() },
				{ icon: 'reboot', label: t('con.reconnect'), run: () => { retries = 0; connect(); } }
			]}
		/>
		<label class="flex items-center gap-2"><input type="checkbox" bind:checked={viewOnly} onchange={() => rfb && (rfb.viewOnly = viewOnly)} /> {t('con.viewOnly')}</label>
	</div>
	<details class="text-sm">
		<summary class="cursor-pointer">{t('con.typeText')}</summary>
		<form class="mt-2 grid gap-2" onsubmit={write}>
			<textarea class="input h-20 w-full font-mono" aria-label={t('con.typeText')} aria-describedby="type-help" autocomplete="off" spellcheck="false" bind:value={text}></textarea>
			<p id="type-help" class="text-xs text-slate-600">{t('con.typeHelp')}</p>
			{#if missing.length}<p class="text-xs text-amber-900" role="status">{t('con.typeMissing', { chars: missing.join(' ') })}</p>{/if}
			<div><button class="btn btn-sm btn-primary" disabled={!text || typing || viewOnly || status !== 'open'}>{t('con.type')}</button></div>
		</form>
	</details>
	{#if status === 'closed'}
		<p class="text-sm text-amber-900" role="alert">
			{clean ? t('con.vncClosed') : t('con.vncFailed')} {t('con.isStopped')}
		</p>
	{/if}
	<div bind:this={screen} class="{tall ? 'h-[calc(100vh-11rem)] min-h-64' : 'h-[28rem]'} overflow-hidden rounded bg-black" aria-label={t('con.screen')}></div>
</div>
