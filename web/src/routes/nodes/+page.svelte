<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { onMount } from 'svelte';
	import { api, errorText, type JoinToken, type NodeEntry } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import JoinOther from '#lib/components/JoinOther.svelte';
	import NodesTable from '#lib/components/NodesTable.svelte';
	import { joinInfo } from '#lib/cluster.ts';
	import { formatTime } from '#lib/format.ts';
	import { can } from '#lib/session.svelte.ts';

	let nodes = $state<NodeEntry[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let loadError = $state<string | null>(null);
	let busy = $state(false);
	let token = $state<JoinToken | null>(null);

	/** Dirección con la que el equipo nuevo llega a este. */
	let address = $state(location.origin);
	/** Este equipo acaba de pasar a otro Nidal: aquí ya no contesta nadie. */
	let gone = $state(false);

	async function load() {
		if (gone) return;
		try {
			nodes = await api<NodeEntry[]>('GET', '/api/nodes');
			loadError = null;
		} catch (e) {
			loadError = errorText(e);
		}
		loaded = true;
	}

	async function newToken() {
		busy = true;
		try {
			token = await api<JoinToken>('POST', '/api/nodes/tokens');
			error = null;
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}

	onMount(() => {
		load();
		const timer = setInterval(load, 5000);
		return () => clearInterval(timer);
	});
</script>

<svelte:head><title>{t('nav.nodes')} · Nidal</title></svelte:head>

<div class="mb-4 flex items-center justify-between gap-2">
	<h1>{t('nav.nodes')}</h1>
	{#if can('Sys.Modify')}<button type="button" class="btn btn-primary" disabled={busy} onclick={newToken}>{t('nodes.join')}</button>{/if}
</div>
<ErrorBanner message={error ?? loadError} />

{#if token}
	<section class="card mt-3" aria-labelledby="join-h">
		<h2 id="join-h">{t('nodes.join')}</h2>
		<p class="text-sm text-slate-600">{t('nodes.tokenText', { time: formatTime(token.expires_at) })}</p>
		{#if token.ca}
			<div class="mt-3 grid gap-3">
				<div>
					<label for="join-addr" class="mb-1 block text-sm font-medium">{t('nodes.address2')}</label>
					<input id="join-addr" class="input max-w-md" bind:value={address} aria-describedby="join-addr-help" />
					<p id="join-addr-help" class="mt-1 text-xs text-slate-600">{t('nodes.addressHelp')}</p>
				</div>
				<div>
					<label for="join-info" class="mb-1 block text-sm font-medium">{t('nodes.info')}</label>
					<textarea id="join-info" class="input h-24 w-full font-mono text-xs" readonly value={joinInfo(address, token)} onfocus={(e) => e.currentTarget.select()}></textarea>
				</div>
			</div>
		{/if}
		<details class="mt-3 text-sm">
			<summary class="cursor-pointer">{t('nodes.byConsole')}</summary>
			<p class="mt-1 text-slate-600">{t('nodes.consoleText1')} <code>tls/ca.pem</code> {t('nodes.tokenText2')}</p>
			<pre class="mt-2 overflow-x-auto rounded bg-slate-100 p-2"><code
					>nidal node join {address} {token.token} --name {t('nodes.namePh')} --url https://{t('nodes.ipPh')}:8443 --ca-cert ca.pem
nidal-server --agent-only --client-ca /var/lib/nidal/tls/control-ca.pem</code
				></pre>
		</details>
		<div class="mt-2"><Actions items={[{ icon: 'reboot', label: t('nodes.refresh'), run: load }]} /></div>
	</section>
{/if}

{#if loaded}
	<div class="card table-wrap mt-3">
		<NodesTable {nodes} showId />
	</div>
{/if}

<!-- Solo un Nidal sin otros nodos puede pasar a ser nodo de otro. -->
{#if loaded && nodes.length === 1 && can('User.Modify')}<JoinOther onjoined={() => (gone = true)} />{/if}
