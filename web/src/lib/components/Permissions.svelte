<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type GroupView, type Instance, type RoleView, type UserView } from '#lib/api/client.ts';
	import Actions from './Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t, type Key } from '#lib/i18n/index.svelte.ts';
	import { session } from '#lib/session.svelte.ts';
	import { vmLabel } from '#lib/format.ts';
	import { named } from '#lib/stores/vms.svelte.ts';

	/** Con `vm`, los que valen para esa VM; sin ella, todos. */
	let { vm }: { vm?: Instance } = $props();

	let users = $state.raw<UserView[]>([]);
	let groups = $state.raw<GroupView[]>([]);
	let roles = $state.raw<RoleView[]>([]);
	let vms = $state.raw<Instance[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);
	/** Ruta en la API del usuario o grupo elegido. */
	let who = $state('');
	let role = $state('VMUser');
	/** VM en la que se añade; vacía, todo el nodo. */
	let where = $state('');

	let holders = $derived([
		...users.map((u) => ({ base: `/api/users/${u.id}`, name: u.username, grants: u.grants })),
		...groups.map((g) => ({ base: `/api/groups/${g.id}`, name: t('perm.group', { name: g.name }), grants: g.grants }))
	]);
	let rows = $derived(holders.flatMap((h) => h.grants.filter((g) => !vm || !g.vm_id || g.vm_id === vm.id).map((g) => ({ ...h, g }))));
	// El rol Administrator solo se asigna a usuarios.
	let choices = $derived(roles.filter((r) => r.role !== 'Administrator' || !who.startsWith('/api/groups/')));

	async function load() {
		try {
			[users, groups, roles, vms] = await Promise.all([
				api<UserView[]>('GET', '/api/users'),
				api<GroupView[]>('GET', '/api/groups'),
				api<RoleView[]>('GET', '/api/roles'),
				vm ? [] : api<Instance[]>('GET', '/api/instances')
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

	/** Qué permite un rol: su descripción si es predefinido o sus privilegios si es propio. */
	function allows(role: string): string {
		const r = roles.find((x) => x.role === role);
		return !r || r.builtin ? t(`role.${role}` as Key) : r.privileges.join(', ');
	}
	/** El propio rol de administrador no se quita. */
	const own = (base: string, g: { role: string; vm_id?: string | null }) => base === `/api/users/${session.me?.id}` && g.role === 'Administrator' && !g.vm_id;

	function add(e: SubmitEvent) {
		e.preventDefault();
		act(() => api('POST', `${who}/grants`, { role, vm: vm?.id ?? (where || null) }));
	}
</script>

<section class="card mt-4" aria-label={vm ? t('nav.permissions') : t('nav.grants')}>
	{#if vm}
		<h2>{t('nav.permissions')}</h2>
		<p class="text-sm text-slate-600">{t('perm.intro')} <a class="link" href="/permissions">{t('nav.grants')}</a></p>
	{/if}
	<ErrorBanner message={error} />
	{#if loaded}
		<div class="table-wrap mt-2">
			<table>
				<thead><tr><th>{t('perm.who')}</th><th>{t('users.role')}</th><th>{t('users.where')}</th><th>{t('users.allows')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
				<tbody>
					{#each rows as r (`${r.base}/${r.g.id}`)}
						<tr>
							<td>{r.name}</td>
							<td>{r.g.role}</td>
							<td>{!r.g.vm_id ? t('users.wholeNode') : vm ? t('perm.thisVm') : named(r.g.vm_id, r.g.vm_name ?? r.g.vm_id)}</td>
							<td class="text-sm whitespace-normal">{allows(r.g.role)}</td>
							<td class="text-right">
								<Actions of={r.name} items={[(vm ? !!r.g.vm_id : !own(r.base, r.g)) && { icon: 'close', label: t('users.remove'), name: t('users.removeRole', { role: r.g.role, name: r.name }), disabled: busy, run: () => act(() => api('DELETE', `${r.base}/grants/${r.g.id}`)) }]} />
							</td>
						</tr>
					{:else}
						<tr><td colspan="5">{t('perm.none')}</td></tr>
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
			{#if !vm}
				<div>
					<label for="perm-where" class="block text-sm">{t('users.where')}</label>
					<select id="perm-where" class="input" bind:value={where}>
						<option value="">{t('users.wholeNode')}</option>
						{#each vms as v (v.id)}<option value={v.id}>{vmLabel(v)}</option>{/each}
					</select>
				</div>
			{/if}
			<button class="btn btn-primary" disabled={busy || !who || !role}>{t('users.addRole')}</button>
		</form>
	{/if}
</section>
