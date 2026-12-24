<script lang="ts">
	import { api, errorText, type Instance, type NodeView } from '#lib/api/client.ts';
	import { t } from '#lib/i18n/index.svelte.ts';

	let { node, onerror }: { node: string; onerror: (message: string | null) => void } = $props();

	type Action = 'reboot' | 'shutdown';
	let action = $state<Action>('reboot');
	let hostname = $state('');
	let running = $state(0);
	let typed = $state('');
	/** Ya pedido: los botones no vuelven. */
	let asked = $state<Action | null>(null);
	let busy = $state(false);
	let dialog = $state<HTMLDialogElement>();
	let base = $derived(`/api/nodes/${encodeURIComponent(node)}`);

	async function ask(a: Action) {
		busy = true;
		onerror(null);
		try {
			const [view, vms] = await Promise.all([api<NodeView>('GET', base), api<Instance[]>('GET', '/api/instances')]);
			hostname = view.info.hostname;
			running = vms.filter((v) => v.node === node && v.observed_state !== 'stopped').length;
			action = a;
			typed = '';
			dialog?.showModal();
		} catch (e) {
			onerror(errorText(e));
		}
		busy = false;
	}

	async function confirm() {
		busy = true;
		try {
			await api('POST', `${base}/power`, { action, hostname: typed });
			asked = action;
		} catch (e) {
			onerror(errorText(e));
		}
		busy = false;
		dialog?.close();
	}
</script>

{#if asked}
	<p role="status" class="text-sm text-slate-600">{t(asked === 'reboot' ? 'pw.rebooting' : 'pw.stopping')}</p>
{:else}
	<div class="flex flex-wrap gap-2">
		<button type="button" class="btn" disabled={busy} onclick={() => ask('reboot')}>{t('pw.reboot')}</button>
		<button type="button" class="btn btn-danger" disabled={busy} onclick={() => ask('shutdown')}>{t('pw.shutdown')}</button>
	</div>
{/if}

<dialog bind:this={dialog} class="m-auto w-full max-w-md rounded-lg bg-white p-4 text-inherit backdrop:bg-black/40" aria-labelledby="power-h">
	<form
		onsubmit={(e) => {
			e.preventDefault();
			confirm();
		}}
	>
		<h2 id="power-h">{t(action === 'reboot' ? 'pw.rebootTitle' : 'pw.shutdownTitle', { name: hostname })}</h2>
		<div class="my-3 grid gap-2 text-sm">
			{#if running}<p>{t('pw.running', { n: running })}</p>{/if}
			<p>{t(action === 'reboot' ? 'pw.reboots' : 'pw.stays')}</p>
			{#if node !== 'local'}<p>{t('pw.ha')}</p>{/if}
		</div>
		<label for="power-name" class="block text-sm">{t('pw.type', { name: hostname })}</label>
		<input id="power-name" class="input" bind:value={typed} autocomplete="off" />
		<div class="mt-3 flex justify-end gap-2">
			<button type="button" class="btn" onclick={() => dialog?.close()}>{t('common.cancel')}</button>
			<button class="btn btn-danger" disabled={typed !== hostname || busy}>{t(action === 'reboot' ? 'pw.reboot' : 'pw.shutdown')}</button>
		</div>
	</form>
</dialog>
