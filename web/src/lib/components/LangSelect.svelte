<script lang="ts">
	import { i18n, setLang, t, type Lang } from '#lib/i18n/index.svelte.ts';
</script>

<select
	class="rounded border border-slate-300 bg-white px-1 py-1 text-sm"
	aria-label={t('lang.label')}
	value={i18n.lang}
	onchange={(e) => setLang(e.currentTarget.value as Lang)}
>
	<option value="en">English</option>
	<option value="es">Español</option>
</select>
