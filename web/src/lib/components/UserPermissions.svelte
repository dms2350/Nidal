<script lang="ts">
	import { api, errorText, type Instance, type Priv, type UserPermissions, type UserView } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t, type Key } from '#lib/i18n/index.svelte.ts';

	/** Lo que puede hacer de verdad un usuario, sumando lo suyo y lo de sus grupos. */
	let { user, onclose }: { user: UserView; onclose: () => void } = $props();

	let rows = $state.raw<{ where: string; privs: Priv[] }[] | null>(null);
	let error = $state<string | null>(null);

	$effect(() => {
		const id = user.id;
		rows = null;
		error = null;
		Promise.all([api<UserPermissions>('GET', `/api/users/${id}/permissions`), api<Instance[]>('GET', '/api/instances')])
			.then(([p, vms]) => {
				if (id !== user.id) return;
				rows = [
					{ where: t('users.wholeNode'), privs: p.privileges },
					...Object.entries(p.vm_privileges).map(([vm, privs]) => ({ where: vms.find((v) => v.id === vm)?.name ?? vm, privs }))
				].filter((r) => r.privs.length);
			})
			.catch((e) => (error = errorText(e)));
	});
</script>

<section class="card mt-4" aria-label={t('users.permsOf', { name: user.username })}>
	<div class="flex items-start justify-between gap-3">
		<h2>{t('users.permsOf', { name: user.username })}</h2>
		<Actions items={[{ icon: 'close', label: t('common.close'), run: onclose }]} />
	</div>
	<p class="text-sm text-slate-600">{t('users.permsIntro')}</p>
	<ErrorBanner message={error} />
	{#if rows}
		<div class="table-wrap mt-2">
			<table>
				<thead><tr><th>{t('users.where')}</th><th>{t('users.privileges')}</th></tr></thead>
				<tbody>
					{#each rows as r (r.where)}
						<tr>
							<td class="align-top">{r.where}</td>
							<td class="whitespace-normal"><ul class="text-sm">{#each r.privs as p (p)}<li><strong>{p}</strong>: {t(`priv.${p}` as Key)}</li>{/each}</ul></td>
						</tr>
					{:else}
						<tr><td colspan="2">{t('users.noRoles')}</td></tr>
					{/each}
				</tbody>
			</table>
		</div>
	{:else if !error}
		<p class="mt-2 text-sm">{t('layout.loading')}</p>
	{/if}
</section>
