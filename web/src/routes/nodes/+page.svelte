<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { onMount } from 'svelte';
	import { api, errorText, type JoinToken, type NodeEntry } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import NodesTable from '#lib/components/NodesTable.svelte';
	import { formatTime } from '#lib/format.ts';
	import { can } from '#lib/session.svelte.ts';

	let nodes = $state<NodeEntry[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let loadError = $state<string | null>(null);
	let busy = $state(false);
	let token = $state<JoinToken | null>(null);

	async function load() {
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
		<p class="text-sm text-slate-600">
			{t('nodes.tokenText1', { time: formatTime(token.expires_at) })}
			<code>tls/ca.pem</code> {t('nodes.tokenText2')}
		</p>
		<pre class="mt-2 overflow-x-auto rounded bg-slate-100 p-2 text-sm"><code
				>nidal node join {location.origin} {token.token} --name {t('nodes.namePh')} --url https://{t('nodes.ipPh')}:8443 --ca-cert ca.pem
nidal-server --agent-only --client-ca /var/lib/nidal/tls/control-ca.pem</code
			></pre>
		<button type="button" class="btn btn-sm mt-2" onclick={load}>{t('nodes.refresh')}</button>
	</section>
{/if}

{#if loaded}
	<div class="card table-wrap mt-3">
		<NodesTable {nodes} showId />
	</div>
{/if}
