<script lang="ts">
	import Actions from './Actions.svelte';
	import { api, type CloudInit, type Instance } from '#lib/api/client.ts';
	import { t } from '#lib/i18n/index.svelte.ts';

	/** Cómo entrar en una VM con cloud-init. En las demás no sale nada: su usuario lo sabe quien la instaló. */
	let { vm }: { vm: Pick<Instance, 'id' | 'ip' | 'image_format'> } = $props();

	let user = $state('');
	let copied = $state(false);
	let command = $derived(`ssh ${user}@${vm.ip}`);

	$effect(() => {
		if (vm.image_format === 'iso') return;
		api<CloudInit>('GET', `/api/instances/${vm.id}/cloud-init`).then((c) => (user = c.ssh_keys.length ? c.user : ''), () => {});
	});

	async function copy() {
		await navigator.clipboard.writeText(command);
		copied = true;
	}
</script>

{#if user}
	<dt class="text-slate-600">{t('vmd.enter')}</dt>
	<dd>
		{#if vm.ip}
			<code class="break-all select-all">{command}</code>
			<span class="inline-block align-middle"><Actions items={[{ icon: copied ? 'check' : 'copy', label: t(copied ? 'vmd.copied' : 'vmd.copyCmd'), run: copy }]} /></span>
		{:else}{t('vmd.enterUser', { user })}{/if}
	</dd>
{/if}
