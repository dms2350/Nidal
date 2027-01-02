<script lang="ts">
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type MetricServer } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import StateDot from '#lib/components/StateDot.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { tr } from '#lib/i18n/messages.ts';
	import { can } from '#lib/session.svelte.ts';

	const KIND = { influxdb: 'InfluxDB', graphite: 'Graphite' } as const;

	let servers = $state.raw<MetricServer[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let done = $state('');
	let busy = $state(false);

	// Servidor que se está editando, en el mismo formulario.
	let editing = $state.raw<MetricServer | null>(null);
	let form = $state<HTMLFormElement>();
	let name = $state('');
	let kind = $state<MetricServer['kind']>('influxdb');
	let address = $state('');
	let org = $state('');
	let bucket = $state('');
	let token = $state('');
	let prefix = $state('nidal');
	let enabled = $state(true);
	let fieldErr = $state<Record<string, string>>({});

	let editable = $derived(can('Sys.Modify'));

	async function load() {
		try {
			servers = await api<MetricServer[]>('GET', '/api/metric-servers');
			loaded = true;
		} catch (e) {
			error = errorText(e);
		}
	}
	onMount(() => {
		load();
		// El estado del último envío cambia solo.
		const timer = setInterval(load, 10_000);
		return () => clearInterval(timer);
	});

	function edit(x: MetricServer | null) {
		editing = x;
		name = x?.name ?? '';
		kind = x?.kind ?? 'influxdb';
		address = x?.address ?? '';
		org = x?.org ?? '';
		bucket = x?.bucket ?? '';
		token = '';
		prefix = x?.prefix || 'nidal';
		enabled = x?.enabled ?? true;
		fieldErr = {};
		if (x) form?.scrollIntoView({ block: 'nearest' });
	}

	async function act(f: () => Promise<unknown>) {
		busy = true;
		error = null;
		done = '';
		fieldErr = {};
		try {
			await f();
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
		await load();
		busy = false;
	}

	function save(e: SubmitEvent) {
		e.preventDefault();
		act(async () => {
			const body = { name, kind, address, org, bucket, token: token || null, prefix, enabled };
			if (editing) await api('PUT', `/api/metric-servers/${editing.id}`, body);
			else await api('POST', '/api/metric-servers', body);
			edit(null);
		});
	}

	const test = (x: MetricServer) =>
		act(async () => {
			await api('POST', `/api/metric-servers/${x.id}/test`);
			done = t('ms.tested', { name: x.name });
		});

	function remove(x: MetricServer) {
		if (!confirm(t('ms.confirmRemove', { name: x.name }))) return;
		act(async () => {
			await api('DELETE', `/api/metric-servers/${x.id}`);
			if (editing?.id === x.id) edit(null);
		});
	}
</script>

{#snippet field(id: string, label: string, key: string, get: () => string, set: (v: string) => void, extra: Record<string, unknown> = {})}
	<div>
		<label for={id} class="mb-1 block text-sm font-medium">{label}</label>
		<input {id} class="input" autocomplete="off" bind:value={get, set} aria-invalid={!!fieldErr[key]} {...extra} />
		{#if fieldErr[key]}<p class="mt-1 text-sm text-red-800">{fieldErr[key]}</p>{/if}
	</div>
{/snippet}

<svelte:head><title>{t('nav.metricServers')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.metricServers')}</h1>
<p class="mb-4 max-w-3xl text-sm text-slate-600">{t('ms.intro')}</p>
<ErrorBanner message={error} />
<p role="status" class="text-sm">{done}</p>

<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('bk.kind')}</th><th>{t('nt.address')}</th><th>{t('ms.dest')}</th>{#if editable}<th><span class="sr-only">{t('col.actions')}</span></th>{/if}</tr></thead>
		<tbody>
			{#each servers as x (x.id)}
				<tr class={[!x.enabled && 'opacity-60']}>
					<td class="whitespace-normal"><span class="whitespace-nowrap"><StateDot state={!x.enabled ? 'stopped' : x.error ? 'error' : 'running'} text={t(!x.enabled ? 'nt.off' : x.error ? 'ms.failing' : 'nt.on')} /> {x.name}</span>{#if x.enabled && x.error}<div class="text-xs text-red-800">{tr(x.error)}</div>{/if}</td>
					<td>{KIND[x.kind]}</td>
					<td><code class="text-xs">{x.address}</code></td>
					<td>{x.kind === 'graphite' ? x.prefix : [x.org, x.bucket].filter(Boolean).join(' / ')}</td>
					{#if editable}
						<td>
							<Actions
								of={x.name}
								items={[
									{ icon: 'send', label: t('nt.test'), name: t('nt.testLabel', { name: x.name }), disabled: busy, run: () => test(x) },
									{ icon: 'edit', label: t('common.edit'), name: t('nt.editLabel', { name: x.name }), run: () => edit(x) },
									{ icon: 'trash', label: t('st.remove'), name: t('nt.removeLabel', { name: x.name }), danger: true, disabled: busy, run: () => remove(x) }
								]}
							/>
						</td>
					{/if}
				</tr>
			{:else}
				<tr><td colspan="5" class="text-center text-slate-600">{error ? '–' : loaded ? t('ms.none') : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</div>

{#if editable}
	<form class="card mt-4 grid gap-3 sm:grid-cols-3" bind:this={form} onsubmit={save}>
		<h2 class="sm:col-span-3">{editing ? t('nt.editLabel', { name: editing.name }) : t('ms.add')}</h2>
		<div>
			<label for="ms-kind" class="mb-1 block text-sm font-medium">{t('bk.kind')}</label>
			<select id="ms-kind" class="input" bind:value={kind} disabled={!!editing}>{#each Object.entries(KIND) as [k, label] (k)}<option value={k}>{label}</option>{/each}</select>
		</div>
		{@render field('ms-name', t('col.name'), 'name', () => name, (v) => (name = v), { maxlength: 64, required: true })}
		{@render field('ms-address', t('nt.address'), 'address', () => address, (v) => (address = v), { required: true, placeholder: kind === 'influxdb' ? 'https://influx.lan:8086' : 'graphite.lan:2003' })}
		{#if kind === 'influxdb'}
			{@render field('ms-org', t('ms.org'), 'org', () => org, (v) => (org = v))}
			{@render field('ms-bucket', 'Bucket', 'bucket', () => bucket, (v) => (bucket = v), { required: true })}
			{@render field('ms-token', t('nt.token'), 'token', () => token, (v) => (token = v), { type: 'password', placeholder: editing ? t('nt.keep') : undefined })}
		{:else}
			{@render field('ms-prefix', t('ms.prefix'), 'prefix', () => prefix, (v) => (prefix = v))}
		{/if}
		<label class="flex items-center gap-2 sm:col-span-3"><input type="checkbox" bind:checked={enabled} /> {t('nt.on')}</label>
		<div class="flex gap-2 sm:col-span-3">
			<button class="btn btn-primary" disabled={busy}>{t(editing ? 'common.save' : 'ms.add')}</button>
			{#if editing}<button type="button" class="btn" onclick={() => edit(null)}>{t('common.cancel')}</button>{/if}
		</div>
	</form>
{/if}
