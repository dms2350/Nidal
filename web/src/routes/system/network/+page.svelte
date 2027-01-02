<script lang="ts">
	import { page } from '$app/state';
	import { untrack } from 'svelte';
	import { api, errorText, type HostNetwork, type NetPreview, type Trial } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import StateDot from '#lib/components/StateDot.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import TrialPanel from '#lib/components/TrialPanel.svelte';
	import { BOND_MODES, freeName, full, HASHES, newHosts, usesHash, without, words, type Iface, type NetKind } from '#lib/hostnet.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { tr } from '#lib/i18n/messages.ts';
	import { can } from '#lib/session.svelte.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let base = $derived(`/api/nodes/${encodeURIComponent(node)}/host-network`);
	let now = $state.raw<HostNetwork | null>(null);
	/** Como está, y como quedaría: los cambios esperan aquí hasta aplicarlos. */
	let before = $state.raw<Iface[]>([]);
	let draft = $state.raw<Iface[]>([]);
	let error = $state<string | null>(null);
	let busy = $state(false);
	let preview = $state.raw<NetPreview | null>(null);
	let started = $state(0);
	let token = $state<string | null>(null);
	let hosts = $state.raw<string[] | null>(null);

	/** Hay uno recién puesto sin confirmar: no se empieza otro. */
	let trying = $state(false);
	let edit = $derived(can('Sys.Modify') && !!now && !now.read_only && !trying);
	let dirty = $derived(JSON.stringify(draft) !== JSON.stringify(before));
	let moving = $derived(now ? newHosts(location.hostname, before, draft, now.live) : null);
	const live = (name: string) => now?.live.find((l) => l.name === name);

	// Lo que se estaba cambiando sigue ahí al volver a la página.
	const KEY = 'nidal.hostnet.';
	function keep(next: Iface[]) {
		draft = next;
		preview = null;
		if (JSON.stringify(next) === JSON.stringify(before)) sessionStorage.removeItem(KEY + node);
		else sessionStorage.setItem(KEY + node, JSON.stringify(next));
	}

	async function load(fresh = false) {
		const from = base;
		try {
			const net = await api<HostNetwork>('GET', from);
			if (from !== base) return;
			now = net;
			before = net.ifaces.map(full);
			if (fresh) sessionStorage.removeItem(KEY + node);
			const saved = sessionStorage.getItem(KEY + node);
			draft = saved ? (JSON.parse(saved) as Iface[]) : before;
			error = null;
		} catch (e) {
			if (from === base) error = errorText(e);
		}
	}
	$effect(() => {
		void base;
		now = null;
		preview = null;
		hosts = token = null;
		trying = false;
		untrack(() => load());
	});

	async function see() {
		busy = true;
		error = null;
		try {
			preview = await api<NetPreview>('POST', `${base}/preview`, { ifaces: draft });
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}
	async function apply() {
		const warn = [moving && t(moving.length ? 'hn.warnMove' : 'hn.warnUnknown', { ip: moving.join(', ') }), preview?.cut_vms && t('hn.warnVms', { n: preview.cut_vms }), t('hn.confirm')];
		if (!confirm(warn.filter(Boolean).join('\n\n'))) return;
		busy = true;
		error = null;
		try {
			const trial = await api<Trial>('PUT', base, { ifaces: draft });
			hosts = moving;
			token = trial.token;
			preview = null;
			started++;
			trying = true;
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}

	// ---- editar una
	let dialog = $state<HTMLDialogElement>();
	/** Nombre de la que se edita; `null`, una nueva. */
	let editing = $state<string | null>(null);
	let f = $state<Iface>(full({ name: '', kind: 'bridge' }));
	let lists = $state({ addresses: '', gateways: '', dns: '' });
	/** Lo que se puede meter en ella, o sobre lo que puede ir. */
	let candidates = $derived(draft.filter((i) => i.name !== editing && (f.kind === 'bond' ? i.kind === 'nic' : i.kind !== 'bridge')));
	let parents = $derived(draft.filter((i) => i.name !== editing && i.kind !== 'vlan'));

	function open(i: Iface | null, kind: NetKind = 'bridge') {
		editing = i?.name ?? null;
		f = i ? full(i) : full({ name: freeName(kind, draft), kind, bond_mode: kind === 'bond' ? 'active-backup' : null });
		lists = { addresses: f.addresses.join(' '), gateways: f.gateways.join(' '), dns: f.dns.join(' ') };
		dialog?.showModal();
	}
	function save(e: SubmitEvent) {
		e.preventDefault();
		const next = { ...full($state.snapshot(f)), addresses: words(lists.addresses), gateways: words(lists.gateways), dns: words(lists.dns), hash_policy: usesHash(f.bond_mode) ? f.hash_policy : null };
		keep(editing ? draft.map((i) => (i.name === editing ? next : i)) : [...draft, next]);
		dialog?.close();
	}
	const detail = (i: Iface) =>
		i.kind === 'vlan' ? t('hn.vlanOn', { tag: i.vlan ?? '?', parent: i.parent ?? '?' }) : i.kind === 'bond' ? `${i.ports.join(', ')} · ${i.bond_mode}` : i.kind === 'bridge' ? i.ports.join(', ') || t('hn.noPorts') : (live(i.name)?.mac ?? '');
	const changed = (i: Iface) => draft.find((d) => d.name === i.name) && !before.find((b) => JSON.stringify(b) === JSON.stringify(i));
</script>

<svelte:head><title>{t('nav.hostNet')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.hostNet')}</h1>
<p class="mb-4 text-sm text-slate-600">{t('hn.intro')}</p>
{#key node}<TrialPanel {node} {started} {token} {hosts} onend={() => ((trying = false), (hosts = token = null), load(true))} />{/key}
<ErrorBanner message={error} />
{#if now?.read_only}<p class="card mt-3 text-sm text-amber-800">{t('hn.readOnly')} {tr(now.read_only)}.</p>{/if}

<section class="card table-wrap mt-3" aria-label={t('nav.hostNet')}>
	{#if edit}
		<div class="mb-2">
			<Actions
				button={t('hn.add')}
				items={[
					{ icon: 'net', label: t('hn.addBridge'), run: () => open(null, 'bridge') },
					{ icon: 'copy', label: t('hn.addBond'), run: () => open(null, 'bond') },
					{ icon: 'tag', label: t('hn.addVlan'), run: () => open(null, 'vlan') }
				]}
			/>
		</div>
	{/if}
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('task.kind')}</th><th>{t('hn.address')}</th><th>{t('hn.gateway')}</th><th>{t('hn.detail')}</th>{#if edit}<th><span class="sr-only">{t('col.actions')}</span></th>{/if}</tr></thead>
		<tbody>
			{#each draft as i (i.name)}
				<tr>
					<td><StateDot state={live(i.name)?.up ? 'running' : 'stopped'} text={t(live(i.name)?.up ? 'hn.up' : 'hn.down')} /> <code>{i.name}</code>{#if changed(i)}{' '}<span class="text-xs text-amber-800">({t('hn.changed')})</span>{/if}{#if i.comment}<div class="text-xs whitespace-normal text-slate-600">{i.comment}</div>{/if}</td>
					<td>{t(`hn.kind.${i.kind}`)}</td>
					<td>{#if i.dhcp}DHCP{#if live(i.name)?.addresses.length}<div class="text-xs text-slate-600">{live(i.name)?.addresses.join(', ')}</div>{/if}{/if}{#each i.addresses as a (a)}<div>{a}</div>{/each}{#if !i.dhcp && !i.addresses.length}–{/if}</td>
					<td>{i.gateways.join(', ') || '–'}</td>
					<td class="whitespace-normal">{detail(i)}{i.mtu ? ` · MTU ${i.mtu}` : ''}</td>
					{#if edit}
						<td><Actions
							of={i.name}
							items={[
								{ icon: 'edit', label: t('common.edit'), name: `${t('common.edit')}: ${i.name}`, run: () => open(i) },
								i.kind !== 'nic' && { icon: 'trash', label: t('st.remove'), name: `${t('st.remove')}: ${i.name}`, danger: true, run: () => keep(without(draft, i.name)) }
							]}
						/></td>
					{/if}
				</tr>
			{:else}
				<tr><td colspan="6" class="text-center text-slate-600">{error ? '–' : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</section>

{#if edit && dirty}
	<section class="card mt-3" aria-labelledby="pend-h">
		<h2 id="pend-h">{t('hn.pending')}</h2>
		<p class="text-sm">{t('hn.pendingText')}</p>
		{#if moving}<p class="mt-2 text-sm text-amber-800">{t(moving.length ? 'hn.warnMove' : 'hn.warnUnknown', { ip: moving.join(', ') })}</p>{/if}
		<div class="mt-3 flex flex-wrap gap-2">
			<button type="button" class="btn" disabled={busy} onclick={see}>{t('hn.preview')}</button>
			<button type="button" class="btn btn-primary" disabled={busy || !preview} title={preview ? undefined : t('hn.previewFirst')} onclick={apply}>{t('hn.apply')}</button>
			<button type="button" class="btn" disabled={busy} onclick={() => keep(before)}>{t('hn.discard')}</button>
		</div>
		{#if preview}
			{#each preview.files as p (p.path)}
				<details class="mt-3" open>
					<summary class="cursor-pointer text-sm"><code>{p.path}</code> · {t(p.new == null ? 'hn.fileGone' : p.old == null ? 'hn.fileNew' : 'hn.fileChanged')}</summary>
					<div class="mt-1 grid gap-2 text-xs md:grid-cols-2">
						{#each [[t('hn.before'), p.old], [t('hn.after'), p.new]] as [title, text] (title)}
							{#if text != null}<div><p class="text-slate-600">{title}</p><pre class="overflow-x-auto rounded bg-slate-100 p-2">{text}</pre></div>{/if}
						{/each}
					</div>
				</details>
			{/each}
		{/if}
	</section>
{/if}
<p class="mt-3 text-sm text-slate-600">{t('hn.recover')} <code>nidal-server --recover-network</code></p>

<dialog bind:this={dialog} class="m-auto w-full max-w-lg rounded-lg bg-white p-4 text-inherit backdrop:bg-black/40" aria-labelledby="if-h">
	<form class="grid gap-3" onsubmit={save}>
		<h2 id="if-h">{t(`hn.kind.${f.kind}`)}{editing ? `: ${editing}` : ''}</h2>
		{#if !editing}
			<div><label for="if-name" class="block text-sm">{t('col.name')}</label><input id="if-name" class="input" bind:value={f.name} required maxlength="15" pattern="[a-z][a-z0-9]*" autocomplete="off" /></div>
		{/if}
		{#if f.kind === 'bridge' || f.kind === 'bond'}
			<fieldset>
				<legend class="text-sm">{t(f.kind === 'bridge' ? 'hn.ports' : 'hn.slaves')}</legend>
				<div class="mt-1 flex flex-wrap gap-3 text-sm">{#each candidates as c (c.name)}<label class="flex items-center gap-1"><input type="checkbox" bind:group={f.ports} value={c.name} /> {c.name}</label>{:else}{t('hn.none')}{/each}</div>
			</fieldset>
		{/if}
		{#if f.kind === 'bond'}
			<div><label for="if-mode" class="block text-sm">{t('hn.mode')}</label><select id="if-mode" class="input" bind:value={f.bond_mode} aria-describedby="if-mode-help">{#each BOND_MODES as m (m)}<option value={m}>{m}</option>{/each}</select><p id="if-mode-help" class="mt-1 text-xs text-slate-600">{t('hn.modeHelp')}</p></div>
			{#if usesHash(f.bond_mode)}<div><label for="if-hash" class="block text-sm">{t('hn.hash')}</label><select id="if-hash" class="input" bind:value={f.hash_policy}><option value={null}>{t('hn.hashDefault')}</option>{#each HASHES as h (h)}<option value={h}>{h}</option>{/each}</select></div>{/if}
		{/if}
		{#if f.kind === 'vlan'}
			<div class="grid grid-cols-2 gap-3">
				<div><label for="if-parent" class="block text-sm">{t('hn.parent')}</label><select id="if-parent" class="input" bind:value={f.parent} required>{#each parents as p (p.name)}<option value={p.name}>{p.name}</option>{/each}</select></div>
				<div><label for="if-tag" class="block text-sm">{t('hn.tag')}</label><input id="if-tag" type="number" class="input" min="1" max="4094" bind:value={f.vlan} required /></div>
			</div>
		{/if}
		<label class="flex items-center gap-2 text-sm"><input type="checkbox" bind:checked={f.dhcp} /> {t('hn.dhcp')}</label>
		<div><label for="if-ip" class="block text-sm">{t('hn.fixed')}</label><input id="if-ip" class="input font-mono" bind:value={lists.addresses} placeholder="192.168.1.10/24" autocomplete="off" /></div>
		<div class="grid gap-3 sm:grid-cols-2">
			<div><label for="if-gw" class="block text-sm">{t('hn.gateway')}</label><input id="if-gw" class="input font-mono" bind:value={lists.gateways} placeholder="192.168.1.1" autocomplete="off" /></div>
			<div><label for="if-dns" class="block text-sm">DNS</label><input id="if-dns" class="input font-mono" bind:value={lists.dns} placeholder="1.1.1.1 9.9.9.9" autocomplete="off" /></div>
			<div><label for="if-mtu" class="block text-sm">MTU</label><input id="if-mtu" type="number" class="input" min="1280" max="65520" bind:value={f.mtu} placeholder="1500" /></div>
			<div><label for="if-com" class="block text-sm">{t('nt.comment')}</label><input id="if-com" class="input" maxlength="200" bind:value={f.comment} /></div>
		</div>
		<p class="text-xs text-slate-600">{t('hn.formHelp')}</p>
		<div class="flex justify-end gap-2"><button type="button" class="btn" onclick={() => dialog?.close()}>{t('common.cancel')}</button><button class="btn btn-primary">{t('hn.keep')}</button></div>
	</form>
</dialog>
