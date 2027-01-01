<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type Priv, type RoleView } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t, type Key } from '#lib/i18n/index.svelte.ts';

	let roles = $state.raw<RoleView[]>([]);
	let error = $state<string | null>(null);
	let busy = $state(false);

	/** Formulario de rol propio: `editing` es el rol que se cambia, o `null` si es nuevo. */
	let editing = $state<string | null>(null);
	let roleName = $state('');
	let rolePrivs = $state<Priv[]>([]);
	const allPrivs = $derived(
		(roles.find((r) => r.role === 'Administrator')?.privileges ?? []).filter((p) => p !== 'User.Modify')
	);

	async function load() {
		try {
			roles = await api<RoleView[]>('GET', '/api/roles');
		} catch (e) {
			error = errorText(e);
		}
	}
	onMount(load);

	async function act(f: () => Promise<unknown>) {
		busy = true;
		error = null;
		try {
			await f();
			await load();
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}

	function editRole(r: RoleView | null) {
		editing = r?.role ?? null;
		roleName = r?.role ?? '';
		rolePrivs = r ? [...r.privileges] : [];
	}

	function saveRole(e: SubmitEvent) {
		e.preventDefault();
		act(async () => {
			if (editing) await api('PUT', `/api/roles/${editing}`, { privileges: rolePrivs });
			else await api('POST', '/api/roles', { role: roleName.trim(), privileges: rolePrivs });
			editRole(null);
		});
	}

	function removeRole(r: RoleView) {
		if (!confirm(t('users.confirmDeleteRole', { role: r.role }))) return;
		act(async () => {
			await api('DELETE', `/api/roles/${r.role}`);
			if (editing === r.role) editRole(null);
		});
	}
</script>

<svelte:head><title>{t('users.roles')} · Nidal</title></svelte:head>

<h1 class="mb-3">{t('users.roles')}</h1>
<ErrorBanner message={error} />

<section class="card mt-3" aria-label={t('users.roles')}>
	<div class="table-wrap mt-2">
		<table>
			<thead><tr><th>{t('users.role')}</th><th>{t('users.privileges')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
			<tbody>
				{#each roles as r (r.role)}
					<tr><td>{r.role}</td><td class="text-sm">{r.role === 'Administrator' ? t('users.all') : r.privileges.join(', ')}</td>
						<td class="text-right">
							{#if !r.builtin}
								<Actions
									of={r.role}
									items={[
										{ icon: 'edit', label: t('common.edit'), name: t('users.editRoleBtn', { role: r.role }), href: '#role-h', run: () => editRole(r) },
										{ icon: 'trash', label: t('common.delete'), name: t('users.deleteRoleBtn', { role: r.role }), danger: true, disabled: busy, run: () => removeRole(r) }
									]}
								/>
							{/if}
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	</div>
	<p class="mt-2 text-sm text-slate-600">{t('users.globalOnly')}</p>
</section>

<form class="card mt-6 max-w-3xl" onsubmit={saveRole} aria-labelledby="role-h">
	<h2 id="role-h">{editing ? t('users.editRole', { role: editing }) : t('users.newRole')}</h2>
	{#if !editing}
		<label for="role-name" class="mt-2 block text-sm">{t('col.name')}</label>
		<input id="role-name" class="input" required maxlength="32" pattern="[A-Za-z0-9._\-]+" autocomplete="off" bind:value={roleName} aria-describedby="role-help" />
	{/if}
	<fieldset class="mt-3">
		<legend class="text-sm">{t('users.privileges')}</legend>
		{#each allPrivs as p (p)}
			<label class="mt-1 flex items-baseline gap-2 text-sm"><input type="checkbox" bind:group={rolePrivs} value={p} /> <span><strong>{p}</strong>: {t(`priv.${p}` as Key)}</span></label>
		{/each}
	</fieldset>
	<p id="role-help" class="mt-2 text-sm text-slate-600">{t('users.roleHelp')}</p>
	<div class="mt-3 flex gap-2">
		<button class="btn btn-primary" disabled={busy || rolePrivs.length === 0}>{editing ? t('common.save') : t('common.create')}</button>
		{#if editing}<button type="button" class="btn" disabled={busy} onclick={() => editRole(null)}>{t('common.cancel')}</button>{/if}
	</div>
</form>
