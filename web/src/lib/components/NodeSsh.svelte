<script lang="ts">
	import { api, ApiError, errorText, type HostSsh, type NewSshKey } from '#lib/api/client.ts';
	import Actions from './Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	let { node }: { node: string } = $props();

	let path = $derived(`/api/nodes/${encodeURIComponent(node)}/ssh`);
	let now = $state.raw<HostSsh | null>(null);
	let error = $state<string | null>(null);
	let done = $state('');
	let busy = $state(false);
	let fieldErr = $state<Record<string, string>>({});
	let key = $state('');
	let phrase = $state('');
	let again = $state('');
	/** Solo en esta página: Nidal no la guarda. */
	let made = $state.raw<NewSshKey | null>(null);

	const FILE = 'nidal-ssh.key';
	let command = $derived(`ssh -i ${FILE} root@${node === 'local' ? location.hostname : '<IP>'}`);

	$effect(() => {
		api<HostSsh>('GET', path).then(
			(s) => (now = s),
			(e) => (error = errorText(e))
		);
	});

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
		busy = false;
	}

	function setPassword(password: boolean) {
		if (password && !confirm(t('ssh.confirmPassword'))) return;
		act(async () => {
			now = await api<HostSsh>('PUT', path, { password });
			done = t('common.ok');
		});
	}

	function remove(k: HostSsh['keys'][number]) {
		if (!confirm(t('ssh.confirmRemove', { name: k.comment || k.fingerprint }))) return;
		act(async () => (now = await api<HostSsh>('DELETE', `${path}/keys/${k.id}`)));
	}

	function add(e: SubmitEvent) {
		e.preventDefault();
		act(async () => {
			now = await api<HostSsh>('POST', `${path}/keys`, { key });
			key = '';
		});
	}

	function download() {
		if (!made) return;
		const url = URL.createObjectURL(new Blob([made.private_key], { type: 'application/octet-stream' }));
		const a = Object.assign(document.createElement('a'), { href: url, download: FILE });
		a.click();
		setTimeout(() => URL.revokeObjectURL(url), 10_000);
	}

	function create(e: SubmitEvent) {
		e.preventDefault();
		if (phrase !== again) {
			fieldErr = { again: t('ssh.mismatch') };
			return;
		}
		if (now?.keys.some((k) => k.nidal) && !confirm(t('ssh.confirmReplace'))) return;
		act(async () => {
			made = await api<NewSshKey>('POST', `${path}/new-key`, { passphrase: phrase });
			phrase = again = '';
			download();
			now = await api<HostSsh>('GET', path);
		});
	}
</script>

<section class="card mt-4" aria-labelledby="ssh-h">
	<h2 id="ssh-h">{t('ssh.title')}</h2>
	<p class="text-sm text-slate-600">{t('ssh.intro')}</p>
	<ErrorBanner message={error} />
	<p role="status" class="text-sm text-green-800">{done}</p>
	{#if now}
		<div class="mt-2">
			<label class="flex items-center gap-2"><input type="checkbox" checked={now.password} disabled={busy} onclick={(e) => { e.preventDefault(); setPassword(!now?.password); }} /> {t('ssh.password')}</label>
			<p class={['mt-1 text-xs', now.password ? 'text-amber-800' : 'text-slate-600']}>{t('ssh.passwordHelp')}</p>
		</div>
		<div class="table-wrap mt-4">
			<table>
				<caption class="text-left text-sm font-medium">{t('ssh.keys')}</caption>
				<thead><tr><th>{t('nt.comment')}</th><th>{t('bk.kind')}</th><th>{t('ssh.fingerprint')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
				<tbody>
					{#each now.keys as k, i (i)}
						<tr>
							<td class="whitespace-normal">{k.nidal ? t('ssh.byNidal') : k.comment || '–'}</td>
							<td>{k.kind}</td>
							<td><code class="text-xs">{k.fingerprint}</code></td>
							<td><Actions of={k.nidal ? t('ssh.byNidal') : k.comment || k.fingerprint} items={[{ icon: 'trash', label: t('st.remove'), name: t('nt.removeLabel', { name: k.nidal ? t('ssh.byNidal') : k.comment || k.fingerprint }), danger: true, disabled: busy, run: () => remove(k) }]} /></td>
						</tr>
					{:else}
						<tr><td colspan="4" class="text-center text-slate-600">{t('ssh.noKeys')}</td></tr>
					{/each}
				</tbody>
			</table>
		</div>
		<div class="mt-4 grid gap-6 md:grid-cols-2">
			<form class="grid content-start gap-3" onsubmit={create}>
				<h3 class="font-medium">{t('ssh.create')}</h3>
				<p class="text-xs text-slate-600">{t('ssh.createHelp')}</p>
				<div>
					<label for="ssh-phrase" class="block text-sm">{t('ssh.phrase')}</label>
					<input id="ssh-phrase" class="input" type="password" autocomplete="new-password" bind:value={phrase} aria-invalid={!!fieldErr.passphrase} />
					{#if fieldErr.passphrase}<p class="mt-1 text-sm text-red-800">{fieldErr.passphrase}</p>{/if}
				</div>
				<div>
					<label for="ssh-again" class="block text-sm">{t('ssh.again')}</label>
					<input id="ssh-again" class="input" type="password" autocomplete="new-password" bind:value={again} aria-invalid={!!fieldErr.again} />
					{#if fieldErr.again}<p class="mt-1 text-sm text-red-800">{fieldErr.again}</p>{/if}
				</div>
				<div><button class="btn" disabled={busy}>{t('ssh.create')}</button></div>
				{#if made}
					<div role="status" class="text-sm">
						<p>{t('ssh.made', { file: FILE })}</p>
						<p class="mt-1"><code class="text-xs">{command}</code></p>
						<button type="button" class="btn btn-sm mt-2" onclick={download}>{t('ssh.redownload')}</button>
					</div>
				{/if}
			</form>
			<form class="grid content-start gap-3" onsubmit={add}>
				<h3 class="font-medium">{t('ssh.add')}</h3>
				<div>
					<label for="ssh-key" class="block text-sm">{t('ssh.public')}</label>
					<textarea id="ssh-key" class="input font-mono text-xs" rows="4" spellcheck="false" bind:value={key} placeholder="ssh-ed25519 AAAA…" aria-invalid={!!fieldErr.key}></textarea>
					{#if fieldErr.key}<p class="mt-1 text-sm text-red-800">{fieldErr.key}</p>{/if}
				</div>
				<div><button class="btn" disabled={busy || !key.trim()}>{t('ssh.add')}</button></div>
			</form>
		</div>
	{:else if !error}
		<p class="mt-2 text-sm text-slate-600">{t('layout.loading')}</p>
	{/if}
</section>
