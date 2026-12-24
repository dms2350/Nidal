<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type GroupView, type Instance, type RoleView, type UserView } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	let { vm }: { vm: Instance } = $props();

	let users = $state.raw<UserView[]>([]);
	let groups = $state.raw<GroupView[]>([]);
	let roles = $state.raw<RoleView[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);
	/** Ruta en la API del usuario o grupo elegido. */
	let who = $state('');
	let role = $state('VMUser');

	let holders = $derived([
		...users.map((u) => ({ base: `/api/users/${u.id}`, name: u.username, grants: u.grants })),
		...groups.map((g) => ({ base: `/api/groups/${g.id}`, name: t('perm.group', { name: g.name }), grants: g.grants }))
	]);
	let rows = $derived(holders.flatMap((h) => h.grants.filter((g) => !g.vm_id || g.vm_id === vm.id).map((g) => ({ ...h, g }))));
	// El rol Administrator solo se asigna a usuarios.
	let choices = $derived(roles.filter((r) => r.role !== 'Administrator' || !who.startsWith('/api/groups/')));

	async function load() {
		try {
			[users, groups, roles] = await Promise.all([
				api<UserView[]>('GET', '/api/users'),
				api<GroupView[]>('GET', '/api/groups'),
				api<RoleView[]>('GET', '/api/roles')
			]);
			loaded = true;
		} catch (e) {
			error = errorText(e);
		}
	}
	onMount(load);

	async function act(run: () => Promise<unknown>) {
		busy = true;
		error = null;
		try {
			await run();
			await load();
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}

	function add(e: SubmitEvent) {
		e.preventDefault();
		act(() => api('POST', `${who}/grants`, { role, vm: vm.id }));
	}
</script>

<section class="card mt-4" aria-labelledby="perm-h">
	<h2 id="perm-h">{t('nav.permissions')}</h2>
	<p class="text-sm text-slate-600">{t('perm.intro')} <a class="link" href="/users">{t('nav.users')}</a></p>
	<ErrorBanner message={error} />
	{#if loaded}
		<div class="table-wrap mt-2">
			<table>
				<thead><tr><th>{t('perm.who')}</th><th>{t('users.role')}</th><th>{t('users.where')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
				<tbody>
					{#each rows as r (`${r.base}/${r.g.id}`)}
						<tr>
							<td>{r.name}</td>
							<td>{r.g.role}</td>
							<td>{t(r.g.vm_id ? 'perm.thisVm' : 'users.wholeNode')}</td>
							<td class="text-right">
								{#if r.g.vm_id}
									<button type="button" class="btn btn-sm" disabled={busy} onclick={() => act(() => api('DELETE', `${r.base}/grants/${r.g.id}`))} aria-label={t('users.removeRole', { role: r.g.role, name: r.name })}>{t('users.remove')}</button>
								{/if}
							</td>
						</tr>
					{:else}
						<tr><td colspan="4">{t('perm.none')}</td></tr>
					{/each}
				</tbody>
			</table>
		</div>
		<form class="mt-3 flex flex-wrap items-end gap-3" onsubmit={add}>
			<div>
				<label for="perm-who" class="block text-sm">{t('perm.who')}</label>
				<select id="perm-who" class="input" required bind:value={who}>
					<option value="" disabled></option>
					{#each holders as h (h.base)}<option value={h.base}>{h.name}</option>{/each}
				</select>
			</div>
			<div>
				<label for="perm-role" class="block text-sm">{t('users.role')}</label>
				<select id="perm-role" class="input" required bind:value={role}>
					{#each choices as r (r.role)}<option value={r.role}>{r.role}</option>{/each}
				</select>
			</div>
			<button class="btn btn-primary" disabled={busy || !who || !role}>{t('users.addRole')}</button>
		</form>
	{/if}
</section>
