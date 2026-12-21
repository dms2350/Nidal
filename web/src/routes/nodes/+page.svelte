<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type JoinToken, type NodeEntry } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { formatTime } from '#lib/format.ts';
	import { can } from '#lib/session.svelte.ts';

	let nodes = $state<NodeEntry[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);
	let token = $state<JoinToken | null>(null);

	async function load() {
		try {
			nodes = await api<NodeEntry[]>('GET', '/api/nodes');
			error = null;
		} catch (e) {
			error = errorText(e);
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

	onMount(load);
</script>

<svelte:head><title>Nodos · Nidal</title></svelte:head>

<div class="mb-4 flex items-center justify-between gap-2">
	<h1>Nodos</h1>
	{#if can('Sys.Modify')}<button type="button" class="btn btn-primary" disabled={busy} onclick={newToken}>Unir un nodo</button>{/if}
</div>
<ErrorBanner message={error} />

{#if token}
	<section class="card mt-3" aria-labelledby="join-h">
		<h2 id="join-h">Unir un nodo</h2>
		<p class="text-sm text-slate-600">
			El token se muestra solo ahora, sirve una vez y caduca el {formatTime(token.expires_at)}. En el equipo nuevo, con Nidal instalado y
			una copia de <code>tls/ca.pem</code> de este control:
		</p>
		<pre class="mt-2 overflow-x-auto rounded bg-slate-100 p-2 text-sm"><code
				>nidal node join {location.origin} {token.token} --name NOMBRE --url https://IP-DEL-NODO:8443 --ca-cert ca.pem
nidal-server --agent-only --client-ca /var/lib/nidal/tls/control-ca.pem</code
			></pre>
		<button type="button" class="btn btn-sm mt-2" onclick={load}>Actualizar la lista</button>
	</section>
{/if}

{#if loaded}
	<div class="card table-wrap mt-3">
		<table>
			<thead>
				<tr><th>Nombre</th><th>Id</th><th>Dirección</th><th>VMs</th></tr>
			</thead>
			<tbody>
				{#each nodes as n (n.id)}
					<tr>
						<td><a class="link" href="/nodes/{n.id}">{n.name}</a></td>
						<td><code>{n.id}</code></td>
						<td>{n.url ?? 'este equipo (plano de control)'}</td>
						<td>{n.instances}</td>
					</tr>
				{/each}
			</tbody>
		</table>
	</div>
{/if}
