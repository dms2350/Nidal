<script lang="ts">
	let { message }: { message: string | null | undefined } = $props();
</script>

{#if message}
	<p role="alert" class="rounded border border-red-300 bg-red-50 px-3 py-2 text-sm text-red-900">
		{message}
	</p>
{/if}
